# Online mode on a dedicated server (design proposal)

Status: **approved direction; owner's rulings of 2026-11-25 in §13** (all ruled).
Phase P1 is being built on the local branch `online/p1-server`.
Private co-op fork only, like `online-replication.md` and `online-save.md`. Section 13 lists
the decisions this needs. Section 12 lists the phases; each phase is shippable on its own
and gets its own issue and branch.

Tags as in the rest of the repo: `[observed]` for what the code in this fork does today
(with a file reference), `[design]` for a choice made here, `[hypothesis]` for something
not yet checked.

## 1. Goal

An **online mode**: one NVForever server runs one Mojave, and many players join it, each
with their own character. The server has no screen and no player of its own. The content is
the owner's own: **the original quests do not run** (owner, 2026-11-24: "for online I don't
need the original quests at all"). The world, its NPCs, items and places still come from
`FalloutNV.esm` and the DLC.

Content is made the way New Vegas mods are made: plugins (ESP/ESM) from the GECK or xEdit,
with GECK scripts. On top of that, a set of NVForever script functions for things a
one-player game never needed (§8). Later, code mods (`code-mods.md`) for server logic.

### 1.1 Non-goals

- Running the original story online. Co-op (host plus up to five guests, the original
  quests) stays as it is and keeps working.
- A server browser, accounts shared between servers, or matchmaking. A player joins a
  server by address and has an account on that server (§17). Anything bigger is a later
  design.
- Native server plugins (DLLs). Server logic beyond scripts goes through code mods.
- Changing solo play. With no server running, no new code path runs, and saves stay
  byte-identical, as `online-replication.md` R1 requires of co-op.

## 2. Where we start

What the co-op fork already has, and what each part gives the server [observed]:

| Part | Where | What it gives |
|---|---|---|
| The host runs the world, guests draw it | `engine/nvf-coop/src/net.rs` module notes | The server is a host. Players are guests. |
| Change log, reliable stream, compact actor stream (replication phases 1-3) | `engine/nvforever/src/online/replication.rs`, `engine/nvf-coop/src/{repl,rel}.rs` | A guest's world changes only because the host said so. Actors are sent at 20, 10 or 3 Hz by distance, 18 bytes each. |
| A guest runs no world logic | `Game::world_logic_off`, `crates/fnv-game/src/game.rs:1897` | Clients already run no quest, object or AI scripts. |
| Areas around guests away from the host | `engine/nvforever/src/online/areas.rs` | The host loads 5 x 5 cells around each guest for scripts, packages and AI. |
| Fights away from the host | `engine/nvforever/src/online/far_combat.rs` | Settled by numbers: the host has collision only around its own player. |
| Each other player is an actor in the host's world | `stand_ins`, `engine/nvforever/src/online.rs:2506` | A player's place in the world, its hits, its death. |
| Players' characters in a save | `CoopPlayer`, `crates/fnv-game/src/coop.rs:225` | Actor, actor values, character, effects of players 2-4. |
| Quests of the official masters told apart from mods' | `Game::story_plugins`, `crates/fnv-game/src/game.rs:1926` | The base for "no original quests" (§4). |
| Kill credit shared by everyone in the fight | `crates/fnv-game/src/coop_kills.rs` | The base for "reward everyone who took part" (§7). |
| Quest rewards paid to guests | `crates/fnv-game/src/coop_rewards.rs` | The pattern for paying script rewards to more than one player. |

What the server lacks [observed]:

- **The host is a player.** `FormId::PLAYER_REF`, its camera, its cells, its physics. A
  host with nobody at the keyboard does not exist.
- **Fixed limits.** `MAX_GUESTS = 5` (`engine/nvf-coop/src/net.rs:99`) is part of the
  protocol: changing it bumps `VERSION`. The save keeps players 2-4 only
  (`MAX_PLAYERS = 4`, `crates/fnv-game/src/coop.rs:18`), fewer than the lobby's six.
- **Collision only around the host.** Everywhere else fights are settled by numbers.
- **One script world with one `player`.** Quest state is one per world. A script's
  `player` is the host's player.
- **The game clock stops for the host.** Waiting, sleeping and fast travel move it for
  everyone, and the host's menus and VATS change time.
- **A guest's hit is trusted.** The guest computes its damage and sends the number
  (`decode_hit`, `engine/nvforever/src/online.rs:2137`).

## 3. The model: the server is a host with no player

[design] The server is the co-op host with three changes:

1. **No window and no rendering.** The same `nvforever` program, started with
   `--server`: Bevy without a window or a renderer, keeping the systems that simulate the
   world (the script runtime, AI, combat, physics, `fnv_sim::World`). The co-op tests
   already build apps this way (`MinimalPlugins`, `WindowPlugin { primary_window: None }`,
   `engine/nvforever/src/crash.rs:1032`) [observed]. A separate lean server binary
   without Bevy is possible later, once it is clear which systems the server needs.
2. **Its own player is a ghost.** `PLAYER_REF` still exists, because much of the game
   assumes it [hypothesis: streaming, detection and scripts read it everywhere]. On the
   server it stays at the start place (`--cell`, `--load`), nobody detects it (the
   `tdetect` switch, which leaves the players' stand-ins seen), nothing hurts it (god
   mode), and the players draw no body for it and list it on no map
   (`net::more_flag::GHOST`). Phase 1 keeps it there rather than in an empty cell: co-op
   brings a joining player beside the host (`coop/rejoin.rs`) and a downed one respawns by
   it, so the ghost's place is the spawn point until §11.1's list replaces it. The cells
   around it stay loaded, with full physics there.
3. **Every player is a guest.** Each one is a stand-in actor (`stand_ins`), with its area
   loaded around it (`areas`). Nothing about a player is special any more: the code that
   now asks "is this the host's player?" asks "is this a player?" instead.

What a client does is what a replication guest does today. It draws the server's world
around its own player, runs its own movement, camera, inventory, Pip-Boy and menus, and
sends its actions to the server.

## 4. Content mode: no original quests

[design] A server setting, `quests = own` (default `all` for co-op). With `own`:

- **Quests of the official masters do not start.** No Start Game Enabled quest of
  `FalloutNV.esm` and the DLC masters starts, and nothing starts them later: their
  dialogue lines whose result scripts start or set their stages are not offered.
  `story_plugins` already lists those masters.
- **System quests still run.** Some quests of the masters drive systems, not story:
  radio stations, companions, casinos, challenges, reputation, the hardcore needs
  [observed 2026-11-25: of the masters' 361 start-game-enabled quests, 67 have
  objectives; most of the rest are generic talk, radio, services, companions, perks,
  weather and lighting]. `fnvtool coop online-quests` lists them from the data, and the
  owner rules on the list (D2, `docs/handoff/online-d2-quests.md`). The keep list is a
  file the server reads (`--keep-quests`, proposed: `tools/online/keep-quests.txt`), so a
  server's content can change it. The vendors' and doctors' lines need no entry: a
  server's player is offered the service lines of barred quests (D2).
- **The world stays.** Placed NPCs, vendors, creatures and places stay as the masters
  have them. A quest NPC with no quest is an ordinary NPC. NPCs disabled until a story
  quest enables them stay disabled.
- **Mods' quests run.** Every quest of a plugin that is not one of the masters runs as it
  does in solo, on the server.

## 5. Players in the server's world

### 5.1 Who `player` is in a script

The hard part. In a one-player game, `player` in a script means the player. On the server
there is no such player. [design] Each script run has a **subject**: the player it runs
for. Where a script names `player` (`player.AddItem`, `GetIsReference player`,
`GetDistance player`), it means the subject. The subject is:

| Script | Subject |
|---|---|
| A dialogue line's result script | The player in the conversation |
| An object's OnActivate | The player who activated it |
| A trigger's OnTriggerEnter / OnTriggerLeave | The player who entered or left |
| An object's OnHit, OnDeath (GetKiller) | The player who hit or killed it |
| A personal quest's script and stage results (§6) | The quest's owner |
| A shared quest's script, a world object's GameMode | None (§5.2) |

A script with no subject that names `player` gets the parked player (§3), so its calls do
nothing visible. Scripts written for the server name players through §8's functions
instead.

[observed 2026-11-26] The script runtime reads `player` in one place: every load of a
script's reference list (an expression, a calling reference, an argument, an extender
expression) goes through `Exec::ref_value` (`fnv_script::vm` reads `Token::Ref`, a
call's reference, `Arg::Ref` and `XExpr::Ref` there). The subject is mapped there
(`fnv_game::personal`). What `0x14` stands for beyond the world's actor is not one
place: about 95 uses in 15 files of `fnv_game::functions` read the one player's state
(`Game::player`: XP, perks, karma, reputation), which P5b moves to the character.

### 5.2 What the world's actors take a player for

Already settled for co-op: every player is "the player" for friendship and enmity
(`Game::as_player`, `crates/fnv-game/src/coop.rs:875`) [observed]. On the server that
stays: the players are one side for the world's actors. Players hurt each other by the
PvP rule (§9.5, D6), which co-op's Friendly Fire switch already gates
(`engine/nvforever/src/online.rs`, `friendly_fire`). Factions among players are a later
design.

### 5.3 Characters

A player's character lives on the server, not in the player's own save. [design] The
server keeps each character in its database (§16): what `CoopPlayer` holds for players
2-4 today (actor, actor values, character, effects), its items as rows, and its personal
quests (§6). It is written as §16.3 says. The player's game keeps no save of its
own while on the server. The four-player limit of the co-op save does not apply: these
files are separate. A character is made on the server, in the character creator, the
first time a player joins; a solo save cannot be brought in (D7).

### 5.4 The player layer: away from one `PLAYER_REF`

The owner, 2026-11-25: "we will need to give up `PLAYER_REF`". The engine is built around
one player [observed, counted 2026-11-25: `PLAYER_REF` about 2,080 times in 286 files of
`crates/` (262 of them in `fnv-game`), 650 in 104 files of `engine/nvf-play`, 280 in 61 of
`engine/nvforever`; besides it the single `Game::player` (stats, XP, quests' player
state), the Bevy resource `Player`, the camera, and cell streaming around the player].

[design] It is not removed, it is narrowed:

- **It stays in the data.** Plugins' compiled scripts name the player as reference
  `0x14` [observed: `fnv_sim::FormId::PLAYER_REF`, `crates/fnv-sim/src/form.rs`; every
  `player.` call in a compiled script]. The engine must read `0x14` in any plugin,
  the owner's own included.
- **It stays on the client.** A client has one player of its own: its Pip-Boy, inventory,
  camera, menus. There `PLAYER_REF` is the right model, and nothing changes.
- **On the server it means the subject.** A script's `0x14` resolves to §5.1's subject;
  with no subject, to nobody (calls on it do nothing and are logged). The ghost of §3 goes
  away once the server needs no player of its own.
- **Code asks what it means.** Each `== PLAYER_REF` in server-side code is one of three
  questions, and is rewritten as that question:

  | Helper | Question | Typical code |
  |---|---|---|
  | `is_player(r)` | Is `r` any player? | AI hostility, detection, aggro, damage rules, factions, crime |
  | `subject()` | Which player is this script, conversation or activation for? | Script calls, dialogue results, triggers, quest stages |
  | `players()` | Every player | Rewards, events, what each player is sent |

  Co-op's `Game::as_player` (`crates/fnv-game/src/coop.rs:875`) is the first of these in
  disguise: it maps a player's stand-in to `PLAYER_REF` so code written for one player
  treats it as the player. `is_player` replaces that mapping where the code is reached.
- **A player's state moves to the player.** What `Game::player` holds for the one player
  (stats, XP, perks, karma, reputation, quest progress of §6.2) is held per character
  (§5.3), and read through the subject or the actor.
- **One system at a time**, each with its own smoke scenarios run in solo, co-op and
  server: first those that already see several players (AI, detection, combat, crime:
  `fnv-ai`, `fnv-game` detection and provocation), then scripts and dialogue (subjects),
  then quests and progression, then the rest. Code that is client-only (camera, HUD,
  menus, the Pip-Boy) keeps `PLAYER_REF`.
- **A check keeps it from coming back.** A test lists the files allowed to name
  `PLAYER_REF` in server-side crates and fails when a new one does, the way the settings
  rows' checks keep their table (CLAUDE.md).

## 6. Quests: shared and personal

### 6.1 Shared quests (world events)

A quest with one state for everyone: "raiders attack the caravan at Primm every two
hours, whoever comes takes part". That is how quests work in New Vegas already, and the
server is the world. [design] Such a quest is written with the usual GECK means: a timer
quest, `ResetQuest`, `StartQuest`, stages, NPCs placed disabled in advance. Three things
are new:

- **Real time.** On the server nobody sleeps or waits, and an event "every two hours"
  counts real hours. The engine has `GetSecondsPassed` [observed:
  `crates/fnv-game/src/functions/mod.rs`] but no clock that survives a restart. §8 adds
  one.
- **Who took part.** The players who hit an actor of the event, killed one, or stood in
  its area. The kill-credit rule (`coop_kills.rs`) already decides "in the fight".
- **Rewards for everyone who took part.** §8 adds a function that gives XP, caps or an
  item to each.

### 6.2 Personal quests (dailies)

A quest each player has on their own: "once a day the trader gives you a job, ten
hides". New Vegas has nothing like it: a quest has one state per world. [design] A quest is
**personal** when the server's quest list names it so (§4's file; a plugin cannot flag it
any other way without a new record field). For a personal quest:

- Its stage, objectives, completion and script variables are kept per player, in the
  character (§5.3).
- Its scripts and stage results run with the owner as subject (§5.1).
- `GetStage`, `SetStage`, `GetObjectiveDisplayed` and the like read and write the
  subject's copy. With no subject, they read nothing and write nothing (logged).
- The Pip-Boy of each player shows that player's copy.
- A cooldown ("once a day") is a script variable of the player's copy, compared with
  §8's real clock.

[observed 2026-11-26] Quest state is held in one place, `Game::quests` (stage,
objectives, completion) with the quest script's variables in `Game::instances`, read in
about 100 places. [design] So a subject's copies are swapped into those tables for the
time of its scripts and swapped back (`Game::with_subject`), and none of those places
changes.

## 7. Rewards and credit

[design] For shared quests the server tracks participants per quest: each player who
hit or killed an actor the quest names in a condition or a script, or who was within a
radius of the quest's target while a stage was set. §8's `RewardParticipants` pays each.
Kill XP keeps the co-op rule (the killer 100 %, others in the fight their share). Items
the quest gives go to the subject, if there is one, else to no one.

## 8. New script functions

NVForever's own functions, in NVForever's own words (LEGAL.md). Names and opcodes are
provisional; opcodes come from NVForever's own range, chosen in phase 3. [design]

| Function | What it does |
|---|---|
| `GetRealTimeSeconds` | Seconds since 1970 (UTC), from the server's clock. Survives restarts. **Built (P3).** |
| `IsOnlineServer` | 1 on the server, 0 in solo and co-op. Lets one plugin serve both. **Built.** |
| `GetPlayerCount` | Players on the server now (solo and co-op: the player and co-op's others). **Built.** |
| `GetNthPlayer n` | The actor of player `n` (0-based, in join order), or none. **Built.** |
| `IsPlayer ref` | 1 when `ref` is a player's actor. **Built.** |
| `AddQuestParticipant quest player` | Makes one player a participant (§7). **Built.** |
| `AddQuestParticipantsNear quest ref radius` | Every player within `radius` of `ref`, in its space. **Built.** |
| `AddQuestParticipantsWhoHit quest actor` | Every player in the fight with `actor` (kill credit's rule, `coop_kills`). **Built.** |
| `GetQuestParticipantCount quest` | Players who took part in a shared quest (§7). **Built.** |
| `RewardParticipants quest xp caps [item count]` | Pays each participant, each in its own game. **Built.** |
| `ClearQuestParticipants quest` | Starts a new round of an event. **Built.** |
| `GetSubjectPlayer` | The current script's subject (§5.1), or none. P5b. |
| `ShowMessageToPlayer ref message` | A message on one player's screen. Later. |

They are in NVForever's own catalogue, `crates/fnv-script/data/nvforever_functions.json`,
which every function table adds to the generated one (`fnv_script::table::
NVFOREVER_FUNCTIONS_JSON`). They have no opcodes: they are called by name, as the
extenders' functions are (`fnv_game::online_fns`). The GECK cannot compile them, so a
script that calls them is written as source (SCTX, in xEdit or the in-game editor) with
any compiled bytes; NVForever compiles a unit whose source names one of them from its
source (`fnv_game::source_compile`). `tools/online/make_event_sample.py` writes such a
plugin: an event every N seconds that rewards every player. A plugin that calls them is
for NVForever only.

## 9. Networking for many players

### 9.1 Limits

[design] `MAX_GUESTS` stops being a protocol constant. The server sets its own cap
(`max_players`, default 150, D1); the Hello answer carries it. Slots and ids become a
`u16` where they are a `u8` today. The protocol version goes up once for all of §9.

The host is the hub for every player's state (`net.rs`: it passes each guest's state to
the others) [observed]. At 150 that is 150 x 149 states 20 times a second if each went to
everyone: it must not. Each player's state goes only to the players whose areas it is in
(§9.2).

### 9.2 What each player is sent

The compact actor stream already rates actors by distance and view [observed:
`replication.rs` module notes]. [design] Each player is sent only what is within its own
area (§3, `areas`): actors, changes, presence, speech lines, sounds. The other players are
sent like any actor. Budget per player: `online-replication.md` R4's 30 KB/s in a busy
cell.

### 9.3 Authority

[design] The server checks a player's actions before it applies them:

- **Hits:** the weapon is one the player holds, the target is within the weapon's range
  plus a margin, the shot rate is not above the weapon's, the damage is not above what
  the weapon can do with the player's skills and perks. A hit that fails is dropped and
  logged.
- **Movement:** speed not above what the player's actor can run, plus a margin.
- **Items:** a player's inventory is the server's. A client asks, and the server answers.

This also fixes PvP's lost Damage Threshold bypass and defender perks: the server applies
the hit with both sides' state, as it does for its own NPCs.

### 9.4 Joining

[design] No Steam, no lobby code. A client connects to an address and port; the link is
encrypted (§17.1), then the player logs in or registers (§17.2) and chooses or makes a
character (§17.3). UPnP and Steam relays (`reach`, `steam`) are not used.

### 9.5 PvP and safe zones

[design] PvP is on (D6): a player's hit on another player is applied as any hit, after
§9.3's checks. Co-op's Friendly Fire switch becomes the server's `pvp` setting, on by
default. A **safe zone** is where no player can hurt another; hits there are dropped as
Friendly Fire off drops them today. A server names its safe zones in its settings:

- a whole cell (an interior, or an exterior cell by its grid), or
- a reference of a plugin (a trigger box, an activator, a marker) with a radius: the
  zone is the box's own volume, or the sphere around the marker.

A hit counts as in a safe zone when the attacker or the target stands in one. The HUD
tells a player when they enter or leave one. NPCs still fight players in safe zones.

## 10. Simulation at scale

[hypothesis] The cost that grows with players is the areas: 5 x 5 cells each, with
scripts, AI and packages. Twenty players apart is about 500 cells, a large share of the
Mojave. With 150 (D1), every part of the map a player can reach may be live at once, so
the server must expect to simulate most of the Mojave's exteriors and many interiors
together. [design]

- **Physics in every area.** Collision around each player, not only around the parked
  host, so fights everywhere use the real combat code and `far_combat` is no longer
  needed on the server. The physics world gets one region per area, and overlapping areas
  share one.
- **Measure first.** Bots: the quest pilot (`nvforever --play --pilot`) plays the game
  headless as a player [observed: `docs/status.md`, Quest pilot]. A pilot run as a client
  is a bot. Load tests with 5, 10, 20 bots, recorded with `tools/stress` and
  `tools/profile`.
- **Threads.** `Game::tick` is one thread. For 150 players (D1) one thread will not do
  [hypothesis, to be measured in P4]: areas that share no cell are ticked apart, on the
  compute pool, and joined each frame. That is the biggest change in this design (P8).
  Measuring comes first so it is done where the time actually goes.

## 11. Time, pause and saves

[design]

- **No pause.** A player's menus, Pip-Boy and dialogue pause nothing on the server.
  VATS is the real-time kind only (`rt_vats`).
- **No waiting, sleeping or time skips.** Wait and sleep are refused with a message.
  Fast travel moves the player without moving the clock.
- **The clock runs.** Game time runs at the server's `timescale` setting, real time (1)
  by default (D4). The game's own TimeScale global follows the setting, so scripts that
  read it see the server's.
- **Saves.** The world as a snapshot in the server's database every few minutes and on
  shutdown; characters and items as rows, written as they change (§16). Players cannot
  save or load.

### 11.1 Death and spawn points

[design] (D5) A player whose health runs out dies; co-op's "down" and revive are off on the
server.

- **Everything drops.** The body stays in the world as a container with the whole
  inventory: worn and held items, ammo, caps. Anyone may take from it. It goes after a
  time the server sets (`corpse-minutes`, 10 by default, §26.101), with whatever is left.
- **Respawn.** After a few seconds the player chooses a spawn point and comes back there
  with nothing but the server's starting kit (a setting). The character keeps its level,
  perks, skills and quest progress.
- **Spawn points** are a list in the server's settings: each a plugin reference (an
  XMarker or XMarkerHeading) or a place (worldspace or cell, position, heading). The
  first player join uses the server's first-join list (another setting) the same way.

P1 kept co-op's rule (a downed player revived by another, or respawning beside the
server's own player at the start place); that is gone: the respawn is §26.103's, and the
revive was taken out of the code in §26.111.

## 12. Phases

Each phase is shippable alone and has its own issue and branch.

| Phase | What | Done when |
|---|---|---|
| P1 | `nvforever --server`: no window, parked player, everyone a guest, same 6-player cap | Two clients play together on a server with nobody at it, as they do in co-op today |
| P2 | Content mode `quests = own`, system-quest list from the data | A server with only the masters runs no story quest; the list is reviewed |
| P3 | §8's functions for shared events: real clock, `IsOnlineServer`, players, participants, rewards | A sample plugin's event repeats every N minutes and pays everyone who took part |
| P4 | Player cap from the server, `u16` ids, per-area interest, sent by what each player sees (§21.4) | 16, then 50 bots on one server; bandwidth and frame time recorded |
| P5a | The player layer (§5.4) in AI, detection, combat and crime | Those systems name `PLAYER_REF` only where the list allows; solo, co-op and server smoke scenarios pass |
| P5b | Subjects (§5.1, §5.4), per-character progression, personal quests (§6.2) | A sample daily that each of two players takes and finishes on their own; `0x14` on the server is the subject |
| P6 | Authority (§9.3), a check on every client message (§21.5), each part of a character and an item marked stored, sent to its owner or to all who see it, and changeable by its client or not (§21.2), PvP and safe zones (§9.5) | Forged hits and speeds are refused; a client's change to a part not its to change is refused and logged; PvP applies both sides' perks and Damage Threshold; no hit lands in a safe zone; a shot is checked with lag compensation (§18.2) |
| P7 | The database (§16), written in batches off the frame, characters as the server's own entities (§21.1, §21.3); shared containers (§18.1); death, loot drop, spawn points (§11.1); characters on the server (§5.3); timescale (§11) | A killed player's body holds everything; they respawn at a chosen point; a character made on the server is there after a restart, and after a killed server process; no item is doubled or lost by a trade or a loot cut off by a crash; two players taking one item: one gets it, the other is told it is gone |
| P8 | Physics in every area, areas ticked apart (§10); the own player predicted and reconciled (§18.2) | `far_combat` unused on the server; 150 bots on one server at a steady frame time; a client sending a forged position is pulled back |
| P9 | Code mods' server hooks | After `code-mods.md` M1-M3 |
| I | Instances (§22): player houses, clan bases, dungeons; clans | Two players each enter their own house through one door and see their own furniture; a clan's members share their base's storage; a dungeon is made anew after it is left empty |
| PA | Parties (§23): shared XP, group quests | Two players in a party share a kill's XP at a distance; a group quest moves on for both when either finishes a step, each gets the reward; a player outside the party gets none |
| G | A server with no player of its own (§20): the ghost of §3 removed | The server runs with no `PLAYER_REF` actor; a shared script naming `player` does nothing and is logged; cells load around each player only; no window or rendering; solo and co-op unchanged |
| A1 | Encrypted link (§17.1), registration and log-in (§17.2), character creation checked by the server (§17.3) | A new player registers, makes a character and plays; a forged sheet is refused; nothing readable on the wire (checked with a capture) |
| T1 | `server.toml` (§15, part 2) and the in-game editor's server layer | Spawn points and safe zones placed in the editor are where the server puts players and refuses hits |
| T2 | Admin connection (§15, part 3) | An admin's teleport, give and kick work on a running server; a client without the password gets none |

**P1, built 2026-11-25 (local branch `online/p1-server`).** `nvforever --play --server
[--host <port>] --cell <place>`: hosts at once (47960 by default), the window hidden, god
mode, no sound; the server's own player a ghost (`coop.rs` `server_ghost`,
`net::more_flag::GHOST`, protocol 138): no actor detects it, the players draw no body for
it, list it on no map and get no Interact prompt on it, it revives nobody, and a downed
player respawns at its place without its name. [observed: a server in Goodsprings and two
clients on one PC, 2026-11-25: both joined (players 2 and 3), each drew the other and not
the server, the server made an actor for each and took it away when they left; smoke
scenario `online-server-ghost` passes.] What P1 leaves for later: the window is hidden
but the game still renders, so the server needs a GPU (a renderer-less run is part of P8);
`--cell` takes an exterior only; the masters' quests still run (P2), so their scripts
still give the server's player items and pass them on to the guests (the pre-order packs
did in the check run).

**P2, built 2026-11-25 (same branch).** `--server-quests own` (the default with
`--server`; `all` runs every quest) and `--keep-quests <file>`: `fnv_game::quest_gate`
bars the masters' quests the list does not keep, in `Game::start_quest`, `Game::set_stage`
and the new game's start, and stops those running after a load
(`Game::set_quest_gate`). [observed: a server in Goodsprings, no list: 0 of 361 start,
nothing handed out; with the proposed list: 120 start, 241 barred, every name found;
smoke `online-server-ghost` passes with P2's checks; the synthetic test
`an_online_servers_quest_gate_bars_the_masters_quests_but_the_kept` passes.] D2 ruled the
same day: vendors and doctors only. A server's player (`Game::online_services`, set on a
client whose host's state carries `GHOST`) is offered the service lines of quests that do
not run (`crate::dialogue`, the co-op guests' `Game::guest_lines`), so the towns' vendors
and doctors work while their quests are barred [observed: the synthetic test
`an_online_servers_player_trades_though_the_quest_does_not_run`; a server with the keep
list and a client in Goodsprings' store, 2026-11-25: Chet greets the client, offers "Show
me what you have for sale." and opens his barter menu, 37 rows, with
`VFreeformGoodsprings` barred].

**P3, built 2026-11-26 (same branch).** §8's event functions (`fnv_game::online_fns`),
the catalogue above, source compile for units naming them, and the reward's way to its
player: `net::Progress::OnlineReward` (tag 12, protocol 139), sent by the server to the
one player it is for and taken there as RewardXP and AddItem give it
(`Game::take_online_reward`). [observed 2026-11-26: a server with
`OnlineEventSample.esp` (a round every 20 s) and one client: the script compiled from
source, 4 rounds in 110 s, each making the client a participant and paying 10 XP and 5
caps; the client took all 4 (XP meter, the caps' sound). Tests: the catalogue's, the
source-name rule, and `online_events` (both through compiled source) pass.]

**P5a, first step built 2026-11-26 (same branch).** The player layer (`fnv_game::players`:
`Game::is_player`, `is_any_player`, `players`) and its guard: `tests/player_ref_guard.rs`
fails when a file of `fnv-game`, `fnv-ai` or `fnv-sim` names `PLAYER_REF` more often than
`tests/player_ref_counts.txt` allows (947 uses before, 939 after this step, `players.rs`'s
own six included). The first system moved: the aggro radius (`crate::aggro`) watches every
player and warns and turns on the nearest one it has detected inside its radius
(`Provocations::aggro_target`, `Game::warning_to` names that player); its grudge is on the
players' side (`as_player`), as co-op's other fights are. `awareness` asks `is_any_player`
for "not an NPC". Second step (same day): provocation and detection skip
every player, not only `PLAYER_REF`, where they mean "not an NPC" (a hit's victim taking
a grudge, the evil-faction hearers, helpers, escorts; a detector that need not be
present), so another player's actor never takes a grudge or helps as an NPC (933 uses
left). Grudges and alarms stay keyed by the players' side (`as_player`, §5.2). Third step
(same day): crime's witnesses and kills and the combat groups (a child who never fights,
a side's name, alarm receivers) take every player's actor as a player: killing another
player is no NPC's murder (no karma, no witnesses; PvP is §9.5's) (927 uses left). Fourth step
(same day): `fnv-ai`'s "is this an actor" checks (a package placed on an actor, Find's
moving target and what it reached) take any player's actor as an actor (924 uses left).
P5a's "any player" questions are done; what still names `PLAYER_REF` in these crates is
the player's own state and view (damage and death of the player, XP, greetings and
conversations aimed at the player, the HUD's detection), which P5b moves to the subject
and the character.

**P5b, first step built 2026-11-26 (same branch).** `fnv_game::personal`: `Game::subject`,
`with_subject` (swaps the subject's copies of the personal quests into `Game::quests` and
`instances`, nested calls included), `set_personal`, `personal_owners`; `0x14` mapped to
the subject in `Exec::ref_value`; each frame a personal quest's script runs once per
player whose copy runs, with that player as the subject (`Game::quest_scripts_tick`).
nvforever `--personal-quests <file>`. [observed: the tests `personal_quests` (a copy per
player through SetStage and GetStage from script source; `player` is the subject's actor,
nested subjects restore) pass; fnv-game and fnv-ai tests pass; smoke for the change: 321
passed, 2 known, 7 skipped; of 18 failures 4 passed alone, and the other 14 fail the same
way on the fork's snapshot (6617ba2, rebuilt and run 2026-11-26: the MCM pages need The
Mod Configuration Menu.esp, absent from this Data; the console's `>> ran`; the main-quest
walkthrough numbers, identical)]. Second step (same day): each player has a conversation
of its own on the server (`Game::personal_talk`, swapped into `Game::dialogue` and
`talking_through` by `with_subject`; each frame `update_dialogue` runs for each talker
with it as the subject), and a condition's subject, target and named reference `0x14` is
the subject's actor (`Game::eval_conditions`). [observed: the test
`two_players_each_hold_their_own_conversation` (two players with the one cashier, each
its own choices, one leaves and the other's goes on) passes; smoke: 257 passed, the same
14 failures as the snapshot, the walkthrough numbers identical.] Not yet: the quest
script's per-subject run has no test of its own; Third step (same day): the network part of
talks (`fnv_game::remote_talk`). On a client of a server, a talk with an actor whose base
form is not a master's (the server's own content) is asked of the server
(`net::Progress::TalkStart`, protocol 140); the server runs it with that player as the
subject and sends the conversation as JSON when it changes and every second while open
(`TalkView`); the client shows it as its own without running it and sends its pick
(`TalkChoose`) and leave (`TalkLeave`). The masters' vendors and doctors stay in the
player's own game, where their barter works on its own inventory. Test aid
`NVF_PLAY_TEST_REMOTE_TALK` sends every talk. [observed 2026-11-26: a server
(`--server-quests all`) and a client with the aid, in Goodsprings' store: the server ran
Chet's greeting for the client's player (3 responses), the client showed them as
subtitles, its Goodbye went to the server once, Chet's "Take it easy now." came back,
and the conversation ended on both; the test `a_servers_conversation_is_run_there_and_
shown_here` passes; smoke: 281 passed, the same 14 failures as the snapshot.] Not yet:
activations other than talk (OnActivate with the player as subject); the actor's
OnActivate before a talk; a view sent to every guest, not only its player (bandwidth); a condition's reference parameter naming
`0x14` (GetDistance player) is not mapped; the player's state beyond quests
(`Game::player`); personal copies kept in the database (P7).

Fourth step, **P5b's done-when met** (2026-11-26, same branch). What a script run for a
subject gives or takes, XP (before the player's perks), karma, items added or removed,
goes to that player's own game (`fnv_game::online_fns::PlayerChange`; `net::Progress`
tag 17, protocol 141) instead of the server's own player; the server shares no co-op
rewards (`coop_rewards` off on a server). A talk goes to the server also when the actor
has a line of a quest that is not a master's (its speaker or a `GetIsID` in its or its
quest's conditions, `Game::server_talkers`), so a master's NPC can give a daily while its
barter stays in the player's game. `tools/online/make_daily_sample.py` writes a sample:
Chet gets a greeting and two lines of a daily, OnlineDaily, personal, that starts over
some seconds of real time after it is done. [observed 2026-11-26: a server with the
sample (`--personal-quests`, cooldown 30 s, `quests = own` with the keep list) and two
clients: each took the daily from Chet and finished it at its own time, each copy at its
own stage (the second was offered only "Got any work" while the first's was at stage
10), each got its own 25 XP and 10 caps and nothing of the other's, and the first took it
again after the cooldown; the test `a_subjects_rewards_go_to_its_player` passes.] Not yet:
a two-process smoke scenario (the check was run by hand); the client's own inventory is
not the server's (a quest asking `GetItemCount player` reads the server's stand-in) until
P7; activations other than talk; views sent to every guest.

**P7, first step built 2026-11-26 (same branch).** The database (§16.1): `engine/nvf-store`,
SQLite through `rusqlite` 0.41 (bundled SQLite 3.54.1; 0.32 was refused by `cargo deny`
over RUSTSEC-2026-0459), `server.sqlite3` in the server's home, write-ahead logging,
schema by version (a newer file is refused), tables `characters` and `audit`. Characters
kept on the server (§5.3, D7; nvforever `coop::characters`): a client asks for its
character (every 3 s until answered), the server sends the one kept under the player's
name or "none", the client puts it on its own player (`CoopPlayer::put_on_game`) and from
then on sends its own every minute; the server checks that it reads back and keeps it in
one transaction, and logs joins and saves in `audit` (`net::Progress::CharacterPart`, tag
18, protocol 142, the character zlib-compressed in parts of 900 bytes; the host passes no
guest's requests or characters on). [observed 2026-11-26: a server with a new database
and a client that earned 150 XP: its character was kept (two saves, 221 and 253 bytes);
the server was stopped and started again on the same database, a client with a new home
joined under the same name and was given the kept character, 160 XP; the tests
`nvf-store` (3), `a_kept_character_is_put_back_on_the_player` and the parts' round trip
pass.] Not yet: characters by account (A1; the name is the key); a character sent as a
player leaves (every minute until then); the server's own inventories (§16.2 `items`),
shared containers (§18.1), death and loot drop, spawn points, timescale.

**P7, second step built 2026-11-27 (same branch).** Writes off the frame and items as
rows. `nvf_store::StoreThread`: the server queues its reads and writes; a thread of their
own takes what is queued (up to 1024) and runs it as one transaction in the order queued,
so a read sees every write before it, and answers the reads once committed; quitting
commits what is queued (a flush; dropping the thread does the same). Schema 2: the
characters' level and XP as columns, and `items` (§16.2: owner kind and owner, form, count,
condition, the item's owner, worn, mods, live), one row per inventory group; a character
is kept as its row and its items in one transaction, its state JSON without the
inventory, and put together again when it is sent (nvforever `coop::characters`,
`split_items`, `join_items`); a row of schema 1 keeps its inventory in its state until
next saved. A client sends its character once more as it leaves (the game quits or goes
to the main menu), so the last minute is not lost. Not yet: the client's copy still
decides the items (a server that holds inventories, takes and puts asked of it, comes with
shared containers, §18.1); death and loot drop, spawn points, timescale.

**P7, third step built 2026-11-27 (same branch): shared containers (§18.1).** nvforever
`coop::stash`, reliable item kind 6 (`nvf_coop::repl::Stash`, protocol 145). A client with
a container's menu open (not a pickpocket's) tells the server, and its menu lists the
server's contents in place of its own game's roll (the view, in pages of 96 stacks, again
whenever they change while open). Its menu moves items at once; the container's counts
are compared with the last known each frame (and as the menu closes: Take All closes it),
and the difference goes to the server as takes and puts. The server makes the reference if
no player stood near it yet (its contents rolled once, by the server's numbers: a locker of
leveled lists the server rolled empty is empty for everyone), takes a take only within
`remote_talk::REACH` (600 units) of the player's actor in the same space and only what is
still there (the first request read wins; the rest is refused and the client gives it
back), a put only within reach, logs each move in `audit`, and keeps a container a player
changed as rows of `items` (owner kind `container`, an emptied one as one empty row), put
back on its world when it starts again. [observed 2026-11-27: a server and three clients
at the Goodsprings schoolhouse locker (0x0010AC56, three leveled lists, rolled empty on
the server while a client's own roll had two ashtrays): Box1 put a cap in; Box2 saw it,
took it and put it back; the server was stopped and started on the same database ("1 of
1 containers players changed are as the database keeps them") and Box3 saw the cap. A
client that joined beside the server's player outdoors and opened the locker by a test
aid was refused, 70,000 units away, and given its cap back.] Not yet: condition and mods
in the view (a taken weapon is whole), locked and owned containers' rules, a menu that
waits for the server's contents, refilling, players' bodies (§11.1), two players' takes
at once tried live (the server's rule is the order it reads them).

**P7, fourth step built 2026-11-27 (same branch): death and spawn points (§11.1).**
nvforever `coop::life`, reliable item kind 7 (`nvf_coop::repl::Life`, protocol 146). On a
server's client nobody is down and nobody revives: a player that dies tells the server
where it fell, the server places its body there, a container of its own world
(`NVDuffleBagContainerEmpty`, FalloutNV.esm CONT 0x000FE2F6, "Duffle Bag": no contents, no
script, no refill; [design] it stands for the body until one is drawn), which reaches the
others by replication as any reference the server makes; the client puts everything it
carried in it as stash puts (the Pip-Boy, other non-playable items and quest items stay
with it). The body is a shared container (the third step's rules) and goes after
`--corpse-minutes` (30) with what is left. After 5 s the dead player presses Activate; the
server sends it to the spawn point of `--spawn-points <file>` nearest where it fell in the
same space (else the list's first, else the server's own place) with `--start-kit <file>`,
and it stands up there with its level, perks, skills and quests. Each death and respawn is
in `audit`. [observed 2026-11-27: Dead1 given 50 caps and T-45d power armour by the console
died beside the server's player; its body 0xFF000002 held both, was drawn on the other
client (`meshes\clutter\junk\dufflebag.nif`), and Looter opened it there, took both and
put a cap back; Dead1 came back at the schoolhouse (the list's one point, the locker
0x0010AC56) with the kit's 25 caps and no armour; with `--corpse-minutes 0.25` a body went
after 15 s with its stack, and with no list the player came back at the server's place.]
Not yet: choosing the spawn point, the first-join list, the body drawn as the character's
corpse, bodies kept over a server restart (they are run-time references, which the
database does not keep).

**P7, fifth step built 2026-11-27 (same branch): time and saves (§11).** `--timescale`
(real time, 1, by default; D4) sets the server's TimeScale global, and the host's clock
view carries it (`net::ClockView::scale`, protocol 147): a server's client runs its own
clock at it between the server's clocks, and a jump of its clock (its fast travel) passes
no hours there (its needs do not jump). A server's player waits and sleeps nowhere (the
wait menu's refusal, with the data's "You cannot wait here."), saves nothing (manual,
quick, auto and the scripts' saves: "Cannot save now: an online server keeps your
character"; waiting autosaves dropped), loads nothing (`handoff::leave`) and leaves
without an autosave of its own game. [observed 2026-11-27: a server at TimeScale 1 and a
client: the client took it, GetCurrentTime 12.01 then 12.02 thirty seconds later (at 30
it would have gone a quarter of an hour); `save mine`, QuickSave and the Wait control
refused; no file in the client's saves.] Not yet: the world's snapshot in the database
(§16.2), the pause menu's Save and Load rows greyed for a server's player (they say why
when chosen), no pause checked live [hypothesis: a player's menus pause nothing of the
server's world, which runs in the server's game]).

**P7, sixth step built 2026-11-27 (same branch): its done-when.** The world in the
database (§16.2, nvforever `coop::snapshot`): every `--snapshot-minutes` (5) the server
saves its game as an ordinary save and keeps the file in the database's `world` table
(schema 3, the newest two); a server started without `--load` writes the newest out
beside the database and loads it (one that does not load starts a new world, not the
menu), and the characters' and containers' rows come on it as before. The spawn points
are chosen: a dead player is offered them nearest where it fell first (`Life::Body`'s
names, protocol 148), Jump goes to the next, Activate comes back at the one shown; a line
of `--spawn-points` may name its point (else its cell's or its own name shows). A
character new to the server starts at `--first-join`'s point with the kit. A player that
was too late is told: a take refused because another player was first says so
(`Stash::Refused::gone`), and an open menu that loses an item to another player says
"... was taken by another player". [observed 2026-11-27: the server's console killed
Sunny Smiles (GetDead 0, then 1), a snapshot of 322 KB was kept a minute in, the server
was stopped and started on the same home: "the world comes back from its newest
snapshot", still an online server, GetDead 1. Three new players started at "Goodsprings
mailbox" (the first-join point, named in the spawn list); Dead1 died, was offered
"Goodsprings mailbox" then "Locker" (the schoolhouse, named by its reference), took the
second with Jump and came back there; two looters opened its body at once: one took the
75 caps, the other's menu lost them with "Bottle Cap was taken by another player".
Killed process: a client with 33 caps played through its minute save and left, the
server was killed by its process id (no "server stops" line, the database's write-ahead
log left), started again on the same database, and a client with a new home under the
same name got the character back with its 33 caps (3 item rows).] Of P7's done-when, not
met: "no item is doubled or lost by a trade or a loot cut off by a crash". Players have no
trade yet; and a loot is not one transaction across both sides: a client moves an item in
its own game first and tells the server, whose move is committed with the next batch, and
its character with the next minute's save, so a server crash in between can give the item
back to the container (from the snapshot or its rows) while the client still has it, or
the reverse [design: the fix is the server's own inventories, the client asking and the
server moving both sides in one transaction, §5.3, §21.1]. Also left: the body drawn as
the character's corpse (a duffle bag stands for it), a snapshot at shutdown, a body's time
over a restart, the pause menu's Save and Load rows greyed for a server's player.

**P7, seventh step built 2026-11-27 (same branch): a loot is one transaction.** A take or
a put the server does (`coop::stash`) is kept as one operation of the database
(`nvf_store::Store::move_items`, §16.3's "in one transaction with both sides"): the
container's rows and the change to each moving character's own item rows (taken out of
its stacks of that form, oldest first, or a new row). A crash before it keeps both sides
as they were: the client that moved the item comes back with its character as kept
(`CoopPlayer::put_on_game` puts on its whole inventory), without it; a crash after keeps
both as they are. The run-time containers' (players' bodies') rows are kept too, put back
only on the world's snapshot, where those references have the same numbers
(`coop::snapshot::restored`). [observed 2026-11-27: a client with 40 caps, kept by its
minute save (3 item rows), put one in the schoolhouse locker; the server was killed by its
process id before the next save; started again on the same database, the client (a new
home, the same name) had 39 caps and the locker 1: 40 in all, as before the crash.
Before this step the character's rows still said 40 and the locker 1.] With no trade yet,
this closes the last part of P7's done-when that is built. Not changed: the client's own
game still decides its inventory between saves (what it buys, uses, picks up); the
server's own inventories, a client asking and the server moving, come with P6's checks
(§5.3, §21.1, §21.2).

**Review fixes, 2026-11-28.** A read-only review of the branch (6617ba2..fc7314d) found,
and this fixed: a conversation view over one datagram (1500 bytes read) never arrived,
and was sent again every frame (`Line::remaining` changes): views now go in compressed
parts (`nvf_coop::parts`, protocol 143) and are compared without the time left; a
host's message for one player now goes to that player alone (`Progress::for_one`); a
client could make the server hold or inflate character parts without bound: parts are
limited in count, size and inflation, one serial pending per sender, and dropped when
the sender leaves; characters were kept under the default name `Courier` that every
unnamed player shares, and a client whose kept character did not read replaced it with
a fresh one: neither now; an ordinary co-op host ran a guest's talk request, and a
server ran one with any actor loaded: now only an online server, with the actor within
`remote_talk::REACH` (600 units) of the player's actor; a player's personal copies were
kept by its actor, lost when it came back with a new one: now by its name
(`Game::personal_key`), and a departed player's conversation is dropped; a server-run
conversation's quest holds were cleared every frame: not while anyone talks; a view
still on the way after the player left reopened its conversation: not now. [observed
2026-11-28: the sample daily with two clients inside Chet's store (a talk asked from
the street, behind the store's wall, is refused); a client named `Courier` keeps no
character while one named `Kept2` does; tests nvf-coop (57, the parts' three new),
fnv-game (1316), nvf-play coop_ (71) pass; smoke --area coop: 6 passed, 1 known.]

P1 and P2 do not depend on each other. P3 needs P1. P5a needs P1; P5b needs P5a and P3.
A1 needs P7's database; T1 needs P2 and P3; T2 needs P6 and A1 (admins are accounts). G
needs P7's spawn points and P8's areas and headless run. P8 is the largest, and P4's measurements say where it
starts.

## 13. Decisions for the owner

Ruled by the owner on 2026-11-25 (D1, D3-D7); D2 waits for phase 2's list.

- **D1. Players: aim for 150 on one server.** Phases P1-P3 keep co-op's 6; P4 is
  measured at 16, then 50, then 150 (§9.1, §10). 150 makes threads or areas ticked apart
  (§10) and per-area interest (§9.2) required, not optional.
- **D2. The masters' quests: systems, vendors and doctors only** (owner, 2026-11-25:
  "we only need the vendors and the doctors"). The keep list's 120 system quests run;
  companions, the towns' freeform quests and the story state do not; the service lines
  of barred quests are offered to the server's players (§4,
  `docs/handoff/online-d2-quests.md`).
- **D3. NPCs live on the server.** The masters' placed NPCs, vendors and creatures stay
  and live there, run by the server's AI (§4).
- **D4. Game time: a server setting `timescale`, real time by default** (one game hour per
  real hour, timescale 1). A server may set any other ratio (§11).
- **D5. Death: respawn at one of several spawn points; everything carried drops.** The
  server's spawn points are a list (§11.1). The body keeps the whole inventory, equipped
  items and caps included, for anyone to take.
- **D6. PvP on, with safe zones.** Players can hurt each other everywhere except in safe
  zones the server defines (§9.5).
- **D7. Characters only on the server.** Made there, kept there; no import from a solo
  save (§5.3).
- **D8. Characters per account: no limit** (owner, 2026-11-25). A server setting all the
  same, `characters_per_account`, 0 (no limit) by default (§17.3).
- **D9. Registration open to anyone** (owner, 2026-11-25): `registration = open` by
  default; invite and closed stay as settings (§17.2).
- **D11. Personal quests run on the server** (owner, 2026-11-26), with subjects and
  per-character state (§5.1, §6.2), not in each player's own game with the server only
  checking rewards. The larger change, chosen so no client can cheat a quest's steps.
- **D12. Instanced places: yes** (owner, 2026-11-27: "players and clans can have their
  own bases and houses; dungeons can be like that too"). Player houses, clan bases and
  dungeons are instances; the rest of the Mojave stays one shared world (§22).
- **D10. Loot is shared** (owner, 2026-11-26): every container and body is one copy on
  the server; whoever takes an item first gets it (§18.1). Co-op keeps its own
  per-player loot.

## 14. Risks

- **`PLAYER_REF` everywhere.** Confirmed: about 3,000 uses in some 450 files (§5.4). P1's
  ghost was enough to start; the player layer (P5a, P5b) is long work, done one system
  at a time so solo and co-op keep working after each step.
- **Script subjects.** If `player` is resolved in many places rather than one, §5.1 is a
  big change in the script runtime. P5b starts with that check.
- **Areas cost.** If 20 players need more than one thread can give, the server needs
  threads (§10), and that is the biggest change in this design.
- **Two modes to keep.** Co-op with the original quests and the online server share most
  code. Every change for the server is checked against co-op with the smoke scenarios.

## 15. Server tools: a GECK for the server

The owner, 2026-11-25: "a GECK of some kind for the server". [design] Three parts, none of
them a new content format:

1. **Content stays plugins.** NPCs, items, places, quests and dialogue are made as ESP
   files, in the GECK, xEdit or NVForever's in-game editor (`editor.md`: an editor mode
   inside the game, partly built, behind `editor=1`, that saves plugins the GECK and
   xEdit open, with a quest and dialogue debugger). Every New Vegas modding tool keeps
   working, and so does the owner's own knowledge of them.
2. **The server's settings are one file**, `server.toml` beside the server's saves:
   port, password, `max_players`, `pvp`, `timescale`, `quests` and the quest list (§4,
   §6.2), spawn points and the first-join list (§11.1), safe zones (§9.5), corpse time,
   starting kit. The server reads it at start and checks it (a reference that is not in
   the load order, a zone with no size: refused with the line named). The in-game editor
   gets a **server layer** for it: place a spawn point where the camera is, draw a safe
   zone's box or radius, mark a quest personal or shared, see every spawn point and zone
   drawn in the world, save to `server.toml`.
3. **An admin connection to a running server** (later). A client that joins with the
   server's admin password gets admin commands: teleport, give, kill, kick, ban, restart an
   event, change a setting of `server.toml` that can change live (`pvp`, `timescale`, a
   safe zone). A plugin change still needs a restart: loading changed plugins into a
   running world is out of scope.

Parts 1 and 2 need nothing of the server but P2 and P3; part 3 needs §9.3's checks (P6),
since an admin's commands are actions the server must check like any other.

## 16. Storage: a database

The engine has no database today [observed 2026-11-25: no database crate in any
`Cargo.toml`, none planned in `dependencies.md`]; saves are files in its own format
(`online-save.md`). A server of 150 players that drops loot on death (D5) and keeps
characters only on itself (D7) needs storage where an item moving between two owners
is one transaction, and a crash never leaves it in both or in neither.

### 16.1 The choice

[design] **SQLite, inside the server process** (`rusqlite` with its bundled SQLite):

- one file beside the server's saves, nothing to install or run beside it;
- transactions for every item that changes owner (trade, a body looted, a vendor, a quest
  reward), so nothing is duplicated or lost;
- write-ahead logging (WAL), with writes on a thread of their own, so a frame never waits
  on the disk;
- 150 players' changes are a small load for it when the server writes changes, not the
  whole world, each time [hypothesis: measured in P4 with the bots].

The server reaches it through one storage interface of its own (load a character, move
an item, append to the log, store a world snapshot), so a later move to PostgreSQL (many
servers sharing accounts, an outside web panel) changes that interface's other side
only. The alternative, a pure-Rust store (`redb`), has transactions but no SQL: no
ad-hoc queries for support and the admin connection, so it is second choice.

### 16.2 What is stored where

| Data | How |
|---|---|
| Accounts (§17): name, Argon2id password hash, log-in tokens (hashed), admin flag, bans, invite codes | Tables |
| Characters: name, look, S.P.E.C.I.A.L., skills, perks, traits, level, XP, karma, reputation, place | `characters`, one row each; what does not fit a column (effects, actor values) as the engine's own serialised form |
| Every item a player owns: owner (character, body, or player container), form, count, condition, mods | `items`, one row per stack, so a move is an `UPDATE` in a transaction |
| Personal quests (§6.2): stage, objectives, variables, cooldowns | One row per character and quest |
| Shared events (§6.1, §7): participants, rewards paid | Tables |
| Players' bodies (§11.1): place, the time they go | `bodies`; their items are rows of `items` |
| The world: NPCs, doors, containers, what scripts changed | A snapshot in the engine's save format, stored as a blob every few minutes and at shutdown; the newest two kept |
| Log: items given and taken, trades, PvP kills, admin commands, joins and leaves | `audit`, append only, for support and complaints |

### 16.3 When it is written

- **An item that changes owner:** at once, in one transaction with both sides.
- **A character:** on leaving, on death, every minute, and at once after a trade, a
  purchase or a quest reward.
- **The world:** a snapshot every few minutes (a setting) and at shutdown. After a crash
  the world comes back from the last snapshot and the characters and items from their
  rows, which are newer; an item a snapshot still shows in a container but a row gives to
  a player stays the player's [design: the rows win].

### 16.4 Charter

- The database lives in the server's home, never in the game folder or
  `Documents\My Games\FalloutNV` (install-layout.md).
- It holds no game data beyond FormIDs and what players did: no records, no text of the
  plugins.
- A new dependency: listed in `dependencies.md`, and `cargo deny` checked before it is
  added (rusqlite MIT, SQLite public domain).

## 17. Accounts: registration and character creation

The owner, 2026-11-25: "registration will be needed too, together with making the
character". [design]

### 17.1 The link is encrypted first

The co-op link is plain UDP [observed: `engine/nvf-coop/src/net.rs`, no encryption; the
session token is a `u64` in the Hello]. Anyone on the path could read a password sent
on it, or take over a session by its token. So before any account exists:

- **The link is encrypted** with the Noise protocol (`snow`): each packet after the
  handshake is authenticated and encrypted, and the session token is never sent in the
  clear.
- **The server has a key pair**, made at its first start and kept in its home. A client
  remembers each server's public key on its first connection and refuses a server whose
  key changed (as SSH does), with a message that says so. The server's address card (a
  short code, as co-op's lobby codes are) may carry the key's fingerprint, so a player
  can check it before the first join.

### 17.2 Register, log in

The join screen (co-op's Join Lobby, `nvf_play::lobby`) gets two forms once the link is
up:

- **Log in**: account name, password.
- **Register**: account name, password twice, and an invite code when the server asks for
  one (`registration = open | invite | closed` in `server.toml`, §15; open by default,
  D9).

The server checks and answers:

- **Names**: 3-24 characters, letters, digits, `_` and `-`, unique ignoring case; a list
  of refused words in `server.toml`.
- **Passwords**: at least 8 characters; stored only as an Argon2id hash with its own
  salt (`argon2`), never in a log.
- **Limits**: a few registrations per address per hour, and a pause after failed log-ins
  (per account and per address), so names and passwords cannot be guessed at speed.
- **The answer** is a session token for this connection; a client that drops and comes
  back within `net::GRACE` keeps it, as co-op's token does today.

A client may remember the account name and, if the player ticks it, a long-lived
log-in token (not the password), kept in its home.

### 17.3 Making the character

After logging in, a player with no character on this server makes one (D7: only on the
server); with one, they choose it and play. How many characters an account may have is
a setting (`characters_per_account`, 0 by default: no limit; D8). A player with
characters chooses one from a list, or makes another.

Character creation uses the menus the engine already has, opened one after another on
the client, without the opening's quest:

1. **The look**: the character creator (`nvf_play::creator`, menu 1036): race, sex, face,
   hair.
2. **The name** (`nvf_play::chargen::name`, menu 1051); unique on the server, by the same
   rules as account names.
3. **S.P.E.C.I.A.L.** (the Vigor Tester's menu, `chargen::vigor`, menu 1074).
4. **Tag skills** (menu 1048) and **traits** (menu 1084, `chargen::lists`).

The client sends the finished sheet to the server. The server checks it with the same
rules the menus use (`fnv_game::chargen`: points spent, limits, three tags, at most two
traits, a playable race) and refuses a sheet that breaks them, so a changed client cannot
make a character with 10 in everything. Then the server writes the character (§16),
gives the starting kit and brings the player to the first-join spawn list (§11.1).

### 17.4 Stored

Accounts, log-in tokens (hashed), bans and invite codes are tables of §16's database;
characters belong to an account. Deleting an account (by the player, with the password,
or by an admin) deletes its characters and their items, and is logged.

### 17.5 Built

**A1, first step built 2026-11-27 (same branch): the encrypted link (§17.1).**
`nvf_coop::secure`, protocol 149: every packet of the co-op and online link (the server's
and an ordinary co-op host's alike) goes sealed after a Noise handshake, pattern
`Noise_NX_25519_ChaChaPoly_BLAKE2s` (`snow` 0.10). The joining game asks each address it
would say Hello to; the host answers with its long-lived key, made at its first start and
kept in its home (`host-key.txt`, nvforever `coop::keys`); the joining game keeps each
host's key (`known-hosts.txt`, `<address> <key>`) and refuses a host whose key changed,
once, with a corner line and the log's fingerprints (§17.1's "as SSH does"). A sealed packet
carries its number as the nonce (a stateless transport: a lost or late UDP packet breaks
nothing) and is opened once, within 1024 numbers of the newest; a resent handshake gets
the same answer; a host that cannot open a packet (it started again) answers a reset in the
clear and the guest handshakes again. A game behind a guest (split screen's) handshakes
with the host through it, and the guest's own link seals the wrapper again; a host on the
guest's network that heard its broadcast is asked on its own. In the clear: the handshake,
the reset, and a guest's goodbye to the games behind it. [observed 2026-11-27: a server, and
a client named `Plainword1` joining through a UDP proxy that kept every packet: of 5321, one
handshake each way and 5319 sealed, the name in none; the server kept the character, the
client kept the host's key `28f85a4a…`. A client with another key kept for the server's
address was refused ("has another key (fad9f116…) than when this game joined it
(2064d992…)") and the server never saw it. `nvf-coop` 58 tests (the relay ones on real
sockets).] Not yet: the address card carrying the key's fingerprint.

**A1, second step built 2026-11-27 (same branch): accounts (§17.2).** `nvf-store` schema 4:
`accounts` (name unique ignoring case, the password's Argon2id hash with its own salt,
`argon2` 0.5; never the password) and a character's `account`; registration and log-in run
on the store's thread, off the frame. Protocol 150: reliable item kind 8,
`nvf_coop::repl::Account` (register, log in, the answer), only on the encrypted link.
nvforever `coop::accounts`: a server's client names its account on the command line
(`--account`, `--register`) and its password in `NVF_ACCOUNT_PASSWORD` (never the command
line, which a restarted game logs; taken out of the environment once read), and logs in once
welcomed, again after a server that started again welcomes it anew. The server checks
names (3-24, letters, digits, `_`, `-`; `Courier` is no account's) and passwords (8-128),
answers an unknown name and a wrong password in the same words, keeps one session an
account, takes 3 registrations an address an hour and pauses log-ins a minute after 5
failed ones (of an account or from an address), and puts each in `audit`. A character is
its account's and goes by its name (`coop::characters`): a player logged in to none keeps
nothing, and is told so. [observed 2026-11-27: Cass registered, was given 20 caps and kept;
a log-in to "cass" with a wrong password was refused ("wrong name or password"); Cass
logged in from a new home and had the 20 caps; a client with no account was told nothing
is kept; the password was in none of the server's or the clients' logs nor in the database
file.] Not yet: the log-in screen and a kept log-in token (§17.2's client side), invite
codes and closed registration, refused words, several characters an account (D8).

**A1, third step built 2026-11-28 (same branch): the character made and checked (§17.3).**
`fnv_game::chargen::Sheet` (look, name, the seven attributes, tags, traits) and
`Sheet::check`, the menus' own rules: each attribute 1 to 10 adding up to 40, three different
taggable skills, at most the load order's `iTraitMenuMaxNumTraits` different traits of its
own, a name, and a playable adult race (the actor records' `playable` and not `child`).
Protocol 151: `Account::SheetPart` (the sheet as JSON in `nvf_coop::parts`) and
`Account::SheetAnswer`. nvforever `coop::creation`: a client logged in to an account the
server keeps no character for opens the race menu (the character creator, 1036), the name
(1051), the S.P.E.C.I.A.L. (1074), the tag skills (1048) and the traits (1084) one after
another, sends the sheet and waits; refused, it is told why and the menus open again. The
server takes a sheet only from a player making a character, checks it, and only then keeps
the player's character (`characters::Kept::made_here`) and brings it to the first-join point
with the kit; each sheet is in `audit`. Test aid `NVF_COOP_TEST_SHEET=<JSON>`. [observed
2026-11-28: Forge's sheet of ten in every attribute was refused ("the attributes add up to
70, not 40") and nothing of it kept; Maker's (6, 6, 6, 6, 6, 5, 5; Medicine, Guns, Speech;
"Maker Six") was taken, and Maker logging in from a new home had Strength 6 and Luck 5; the
five menus opened in turn (closed by the test aid).] Not yet: a later save of the character
checked against its sheet (P6: the server holds the character), a character's name unique
on the server, several characters an account.

**A1, fourth step built 2026-11-28 (same branch): the log-in screen (§17.2).**
`nvf_play::account_screen`, shown over the world once a server has welcomed a player whose
game names no account (no `--account`), and again after a refused log-in or registration
with the server's words under it: the account's name, the password as stars (and again, to
make an account), Log in / Make the account, a switch between the two, Leave the server
(the main menu). The form checks the name's rules, the password's length and the two
passwords before it sends anything (`AccountSubmit`, to `coop::accounts`); a refusal keeps
the name and clears the passwords. While it is up no game control reads a key
(`KeyboardCapture`, `crate::pause`). Test aid `NVF_PLAY_TEST_ACCOUNT`. [observed 2026-11-28:
a client with no account was shown the form, made Screen1 through it and the five menus,
and was kept; a second client typed a wrong password, was refused under the form ("wrong
name or password", the name kept, the password cleared), typed the right one and got the
character back; the password was in no log.] Not yet: a log-in kept on the player's PC (a
long-lived token, §17.2's "if the player ticks it"), the mouse on the form while the game
holds the cursor.

## 24. Built: P6

**P6, first step built 2026-11-28 (same branch): hits and moves checked (§9.3).** nvforever
`coop::authority`. A hit a client's game sent for its player is taken only when its weapon
is a weapon of the load order and the one the player's state shows in hand (a thrown weapon
or a mine may have left it), the target is within its melee reach plus 300 units or within
a gun's range (twice its maximum, at least 12 000 units) of the player's actor on the
server, the hits come no faster than twice the weapon's shots a second times its
projectiles (plus 3), and the damage is no more than six times its damage and critical
damage plus 50 [design: generous, against a forged hit]. A move in the same space faster
than 1200 units a second is not taken (a jump of more than 4000 units is a door's or a fast
travel's): the player's actor stays where it last was right, and its hits are judged from
there. Refusals are logged once a second a player and kind, with a count. Test aid
`NVF_COOP_TEST_FORGE=damage:<times>|speed:<units a second>`. The join takes any address
(`localhost`, a PC's name, a domain) and says a failed join on the screen; the server's own
PC makes accounts without the hourly limit. [observed 2026-11-28: three clients shot Chet
with a 10mm pistol: an honest one's hits (15.9) were taken; one forging ×500 was refused
("7938 damage, more than 314"); one forging 3000 units a second was refused its moves
("3139 units in 0.02 s, faster than 1200"), and its hits from where the server held it
("75789 units away"); `localhost:28018` joined; `nosuchhost-xyz` was said on the screen.]
PvP: `--pvp on|off`, on by default on a server (D6, §9.5; co-op's Friendly Fire is off by
default and had stayed off there: the owner's test of 2026-11-28 found players' hits on
each other dropped). [observed 2026-11-28: with PvP on, a client's two pistol hits on
another client were taken (31.6 each) and reached that client's game.]

**P6, second step built 2026-11-28 (same branch): safe zones (§9.5).** nvforever
`coop::zones`, `--safe-zones <file>`, a zone a line: `cell:<EditorID> [name]` (a whole cell)
or `<reference> [radius] [name]` (a sphere round a placed reference, 500 units by default,
by Editor ID or hex FormID); a line naming nothing is left out with a warning. A player's
hit on another player is dropped when the attacker or the target stands in a zone (logged
once a second, with a count); NPCs' hits and players' hits on NPCs land as before. The
server tells a player entering or leaving a zone on its screen (a corner message), through a
new reliable item, a notice (kind 9, protocol 152, at most 200 bytes, the words the
server's). A move after a jump (a door, a fast travel, a script's move) is taken for 1.5
seconds, the body settling where it landed (pushed out of what it landed in, falling to the
ground): before, those moves were refused for a second or two. [observed 2026-11-28: a zone
of 20 000 units round the Goodsprings mailbox: both clients were told "Safe zone:
Goodsprings" on joining, and the shooter's two pistol hits on the other were dropped
("dropped in the safe zone Goodsprings", 2 so far) where without the zone they landed;
with 6000 units, a client moved 20 000 units away was told it left and, moved back, that it
entered again; a line naming no reference was left out.] Not yet: a trigger box's own
volume (a sphere stands for it), zones placed in the editor (T1).

**P6, third step built 2026-11-28 (same branch): PvP with both sides' armour and perks
(§9.5).** A player's game works its hit out against the other player's puppet, which wears
nothing there, and the target's game took its DT and DR off the finished damage: the
attacker's ammunition (an armour-piercing round's DT Mod, a DR Mod), the DT its perks
ignore, a weapon that ignores armour, the target's own DT perks and energy or fire
resistance were lost, and DT came off after the body part's multiplier (a head shot's ×2)
instead of before it. Now the hit carries the attacker's side of the armour step
(`fnv_combat::damage::ArmourIn`: the damage before armour, what the floor is a share of, the
body part's multiplier, the ammunition's DT Mod and DR Mod folded to `× mul + add`, the DT
ignored, and the weapon's flags; protocol 153, a hit up to 96 bytes), the server passes it
on, and the target's game runs the same armour step as any hit (`through_armour`, shared
with `damage::hit`) with its own worn armour, DT and DR, resistances, Companion Nerve and
"Modify Damage Threshold (defender)" perks. A unit test checks that a hit worked out
against an unarmoured stand-in and put through a target's armour deals what the whole hit
against that target deals (ammunition, head shots, Companion Nerve, a child, a weapon
ignoring armour, an energy weapon). The server refuses a hit whose damage before armour is
above what the weapon can deal, a body part multiplier above 10, or more than 200 points of
DT or DR taken away. A far fight's hits (no armour step) take the old way. [observed
2026-11-28: a 10mm pistol head shot from one client on another wearing Metal Armor: "15.8
before armour (×2), DT 15.0, 6.3 dealt" (the floor: a fifth of 15.8, ×2), where before
the armour came off 31.6 (16.6 dealt).] Not yet: a puppet's block (a target blocking the
blow from the front, which the attacker's game decides) is not in the armour step. Still to
do in P6: a refused move pulled back on the client and kept from the others (P8), the
server's own inventories, lag compensation (§18.2), the parts of a character marked
(§21.2).


### 24.1 The owner's online test of 2026-11-28

The owner played the test build 3f142cd (a server, two clients) and listed what was
wrong; [design] what was done about each (protocol 154):

1. **Locked doors**: `--unlock doors|all|none` (doors by default): those locks open for
   anyone, as if unlocked (`fnv_sim::World::set_unlocked`); the server's rules carry it to
   the clients (`Effect::Rules::unlocked`), set each frame so a world loaded anew keeps it.
2. **NPCs without animations** near the clients: the server simulates them without
   drawing them (`coop::areas`) and sent them as walking only on a trip; now whenever its
   AI moves them (residents' `simulated_undrawn`).
3. **NPCs that do not shoot**: a far fight's fighter (`far_combat`) went with its weapon
   holstered (no `DRAWN`) and its heading its walker's: now drawn and aiming, turned to the
   player it fights with the pitch to its chest, so a client plays its attacks and the
   shots of 4. The real fight there (drawn, with physics) is P8's.
4. **Shots not seen**: each game's shots (the player's; on the host its NPCs', a far
   fight's from the shooter's eyes to the player's chest or past it) go to the others as
   `coop_social::wire::Msg::Shots` (the projectile, from the muzzle to where it ended, at
   most 24 a message) and are drawn there as a visual-only shot (`combat::Ghost`); their
   hits stay the shooter's game's.
5. **Health bars over heads**: under each other player's name tag (its health in its state,
   `PlayerState::health`, from its HUD) and over the 12 nearest drawn NPCs out to the name
   tags' far distance (`world_marks::OverheadHealth`), in a co-op or online game with the
   name tags on.
6. **Items on the ground** were per-player loot (story co-op's): online (a server, its
   clients) they are the server's: a client's pickup of any loose item is asked of the
   server (`Loose::Took`), which takes it from every world or, gone already, has it given
   back; items the server makes (an NPC's dropped weapon) reach the clients.
7. **Positions**: the server keeps where it holds each player's actor with its character on
   each save, and puts a player who comes back there (`Life::SpawnAt`); co-op's trip
   beside the host is not made then (`coop::rejoin`).
8. **The character creation menus**: not reproduced yet (the owner's words: controls and
   view); asked for what goes wrong.
9. **Collisions**: the other players' bodies are in each other's way again (not one that is
   down, for a revive), and a client's NPCs stand where the server has them, not pushed off
   their blocks (`residents::Core::follow`).

[observed 2026-11-28: the rules reached both clients ("locks open for anyone: doors"); a
client took a shot glass in the Prospector Saloon and the server took it from every world
("gone for every player"); its shot was drawn on the other client ("1 shot(s) of another
game drawn here"); the other client's screen showed bars over three NPCs; a client that
logged in again was put back in the saloon by the server ("comes back where it was").]

## 25. Built: P8

**P8, first step built 2026-11-28 (same branch): the real world around each player
outdoors, and refused moves pulled back.** [design]

- **Areas drawn with physics.** The server's physics keeps each player's 3 x 3 squares
  loaded as it keeps its own player's (`PhysState::extra_centres`, `cells::plan_with`),
  and its streamer draws them and reads them ahead (`world::server_centres`, the read-ahead
  over several centres, `ReadAhead::also`), for the players outdoors in the server's own
  worldspace (one coordinate frame: nothing overlaps). Their actors there are drawn: rigs,
  bodies, locomotion, the real `npc_combat` and attack clips; `far_combat` is left to the
  actors beyond (it takes undrawn ones only). `coop::areas` keeps such a player's area on a
  server instead of dropping it once drawn.
- **NPCs fight the players there.** An NPC's measurement of a player's actor was dropped
  by the neutral-beyond-the-aggro-radius rule, which spared only `PLAYER_REF`
  (`Game::neutral_out_of_reach` now spares every player, `is_any_player`); and the
  server's ghost no longer measures anyone (its pairs took the round's sight budget).
- **Pulled back.** A player whose moves the server refuses for 0.75 s on end is put back
  where it last moved right, on its own screen too (`Life::SpawnAt`, a notice), at most
  once in 2 s (`Authority::pull_backs`).

[observed 2026-11-28: a client sent to three bark scorpions 50 000 units from the
server's ghost: the server drew them ("drawn here again"), they played their attack clips
there (lunges, "hit at 0.70 s") and hit the client (26.1 each), with no hit from
`far_combat` ("0 hits"); before, the same NPCs were "simulated undrawn". Two Powder
Gangers there saw the client and came at it, and do not attack a solo player there
either.] Not yet: other worldspaces around players (DLC worldspaces, the Strip: their
coordinates overlap the server's own: a step like the interiors' below), each player's frame cost
measured with bots (the done-when's 150), the server without a window (it still draws
what it loads), areas ticked apart on threads, the player's movement predicted and
reconciled (§18.2).

**P8, second step built 2026-11-28 (same branch): the players' interiors, in physics spaces
of their own.** [design] An interior's coordinates overlap the Mojave's and every other
interior's, so the server's one physics world keeps spaces apart (`fnv_phys`): each
collider has a space (0, the played one, unless set: `PhysWorld::set_ref_space`,
`set_actor_space`, which also takes an actor's hit volumes and ragdoll made later);
colliders of two spaces never touch (the contact filter, rapier's pair hook beside the
ragdolls' rules) and a query sees one space (`Filter::space`, 0 by default, so every
system that knows nothing of spaces sees the played one as before); a character moves
against its own space only (`Character::space`). On the server, each player's interior
other than its own place gets a space (1 to 30, kept while held, `coop::areas`,
`PhysState::extra_interiors`): its collision is loaded and tagged
(`cells::plan_with`, `PhysState::insert`), its cell drawn beside the server's place
(`world::Streamer::extra_interiors`), its NPCs drawn with bodies in that space
(`residents::ensure_body`, `PhysState::add_npc_in`), the players there drawn too
(`coop::draw`); detection measures pairs within one space only and casts its lines of
sight there (`detection::Person::space`), and an NPC's shot flies in its shooter's space
(`combat::Flying::space`, `PhysView::space`). Unit tests: a ray sees its own space's floor
only; a box of space 2 falls through space 0's floor onto its own; the physics plan keeps
the players' interiors loaded. [observed 2026-11-28: a client in 3CBoatRentals while the
server's ghost stood in Goodsprings: the server held the interior in space 1 and drew it;
its two giant rats saw the client ("Normal → Combat: detects Player FF000000"), played
their attack clips and bit it (15.9 each), the client took the hits.] Not yet: a player's
own shots and blows are judged by its own game (the server checks them, P6); an
interior's water and lights on the server.

**P8, third step built 2026-11-29 (same branch): the players in other worldspaces.**
[design] A worldspace other than the server's own (the Strip, Freeside, a DLC's) where
players are gets a physics space too, from the same pool of 30 (`coop::areas`,
`PhysState::extra_worlds`): its squares are physics cells of their own
(`cells::PhysCell::World(worldspace, x, y)`), 5 x 5 round each of its players there
(`cells::WORLD_RADIUS`), their references (the cell's and the worldspace's persistent ones,
read once a worldspace) and their terrain (`PhysWorld::insert_terrain_in`, kept apart from
the played worldspace's squares of the same grid) in that space. No cell is drawn there
(the streamer draws one worldspace); the actors of those squares are drawn
(`residents::drawn`) with bodies in that space, the players there too, and detection
gives them that space (`detection::space_of`). Not yet: references of a neighbouring
square that reach into one (`ReachIndex`, the played worldspace's only), a worldspace's
water. A unit test keeps another worldspace's squares round its players and drops the
rest. [observed 2026-11-29: a client in Freeside (FreesideWorld) shot a King: the server
held Freeside in space 1, the Kings' patrol leader came to his ally's help, took cover and
a flank place among three gunmen and fired his 10mm submachine gun; the client took the
hits (7.3, 14.6), and two more Kings'.]

**P8, fourth step built 2026-11-29 (same branch): the server without a window or a GPU.**
[design] `--server` now runs headless (`--server-window` keeps the hidden window and the
GPU, as before): no window (Bevy's window plugin without a primary window, its winit
runner swapped for a loop of its own at 60 frames a second), no GPU device (the renderer
asked for no backend, so no render world is made, no frame drawn, no texture uploaded).
Entities, meshes and skeletons are still made as before (the actors' rigs, their bones
and hit volumes, are what the real combat reads); only their drawing goes. A system that
reads a resource only the renderer makes is not run on such a server, named once in the
log (`stray_commands::HEADLESS`: so far a lighting cluster setting and the leave-to-menu
handoff, neither the server's); a loading screen waits for nothing that drawing alone
needs (`nvf_play::loading::HEADLESS`: pipelines, the Pip-Boy warm-up, lamp shadows, the
screen's own first frame). [observed 2026-11-29: the server alone started in 3.8 s (7 s
with its window and GPU) and kept 2.3 GB (3.2 GB), at a steady 60 frames a second; with a
client, the giant rats of 3CBoatRentals and the bark scorpions far from the ghost fought it
as with the window (their attack clips, hits of 15.9 and 26.1).] Not yet: model and
texture files are still read (the textures uploaded nowhere): a simulation-only load
reading collision and skeletons alone would save more.

**P8, the first load test (2026-11-29).** A game can run headless as a client too
(`--headless` with `--play`): a bot, driven by the test aids. `tools/stress/bots.py`
starts a headless server and up to 5 headless bots (`net::MAX_GUESTS`; P4 raises it), each
sent to its own spot (a fight outdoors far from the server's ghost, a fight in an interior,
Freeside, near Primm, the Goodsprings saloon) and walking about, and sums up the server's
own frame and memory lines; `NVF_SERVER_HZ=0` runs the server unpaced, so its frame time is
what a frame costs. [observed 2026-11-29, one machine of 12 threads, the bots on it too:
no bot 6.9 ms (2.3 GB); 1 (a fight outdoors) 13.3 ms (3.1 GB); 3 (and a fight in an
interior, Freeside) 18.4 ms, worst 20.8 (3.2 GB); 5 40.0 ms, worst 51.6 (3.7 GB). At 60
frames a second the budget is 16.7 ms: 3 busy areas fill it, 5 double it. The bots, full
games each, share the CPU, so these are upper figures.] What a frame spends its time on
per area is the next measurement (`tools/profile`), then where threads help (§10).

**The owner's test of 2026-11-29: two fixes.** [design]

- **NPCs' health bars stayed full**: a guest's copy of an NPC takes no damage (its hits
  are the server's), and the bar read the copy. Now each NPC's health in percent goes with
  its state (`NpcState::health`, `repl::ActorPose::health`, a byte; protocol 155, 25 NPC
  states a packet), the server reading its own world's (`coop::share_npcs`), and a guest's
  bars read what it heard first (`world_marks::NpcHealthHeard`).
- **The others' shots showed only their attack clip**: a shot's copy now carries its
  weapon and who fired it (`combat::ShotCopy`, `wire::Msg::Shots`, 36 bytes a shot; the
  sender's own player named by its body there), and each game draws, besides the
  projectile, the muzzle flash on the shooter's body (`ShotFired`, as for its own shots)
  and the impact where the shot ended, by what its own collision has there (blood on an
  actor, the material's dust or sparks on the world; `combat::fly`). A host's NPCs' shots
  from the real fights go too (P8's drawn areas; before, only `far_combat`'s did).

[observed 2026-11-29: a client watched another shoot Chet in his store, Chet firing back:
"another game's shot by 0xFE00C001 struck 00104C79 (organic): its impact here" and Chet's
shots "struck FE00C001", both shooters' muzzle flashes at their weapons' muzzles; Chet's
bar over his head showed about 55% after the hits.]

**P8, the server's frame profiled (2026-11-29).** With the in-engine span profile
(`--features profile`, `NVF_BOTS_PROFILE` in `tools/stress/bots.py`, which also paces the
bots at 20 frames a second now: unpaced, each took a core from the server). [observed
2026-11-29, one 12-thread machine, the bots on it: the server's own processor time a frame,
once its players' areas were in: about 1.5 ms with no bot, 2.5-3 ms with 3 busy areas (a
fight outdoors, one in an interior, Freeside), 4-6 ms with 5; its wall-clock frame was 10-
30 ms and more, the rest waiting on a machine the bots shared. While a player's new area
came in, 15-45 s at 50-110 ms of processor time a frame: its cells drawn, their models and
textures read (`world::stream`, `texture::read`), a headless server's distant water
(`water::distant_water`, up to 10 ms). In the steady frames, the NPCs' characters'
physics (`phys::tick`: planning, shape casts, ground checks, 2-7 ms of wall time), the
NPCs' states for the guests (`coop::share_npcs`, 3-11 ms of wall time; their health had
been read every frame for every NPC: now 4 times a second), the AI (`ai::think`,
`residents::drive`) and the scripts, and render-side systems a headless server still runs
(material specialisation, light visibility, transform propagation).] So the frame's cost
is not yet threads' business (§10): the next steps are a simulation-only load of a
player's area (collision and skeletons, no models or textures to draw), render-only
systems off on a headless server, and `share_npcs`' cost.

**P8, simulation-only areas on a headless server (2026-11-29).** A headless server
(`--server` without `--server-window`, `--headless`) now draws nothing of what it loads:
each texture it asks for is a 1×1 placeholder, read from no archive
(`nvf_assets::texture::HEADLESS`); a cell's land mesh and grass are not built
(`CellSpawn::start`, whose collision comes from the land's heights apart, `phys`); distant
land, generated distant land (lodgen) and grass are off. Its models are still spawned:
their skeletons, animations and the entities scripts and doors act on are the world it
simulates. And `share_npcs`' cost was the land under each resident it simulates away from
its own place and does not draw: `actor_feet::land_height_in` decoded the cell's LAND
record again for every such resident every frame; it keeps each cell's heights now (512
cells, forgotten all at once past that). [observed 2026-11-29, the same machine and test, 5
bots: the server's processor time a frame while their areas came in down from 30-110 ms to
18-28 ms, steady 4-5 ms; `coop::share_npcs` from 6-7 ms of wall time to about 1 ms;
`water::distant_water` gone; memory up to 2.8 GB instead of 3.7; NPCs still fought the bots
(116 and 57 hits taken by the scorpions' and the rats' bots).] What the loading windows
still spend is the models' entities: their scene spawns, material specialisation, visibility
and transform propagation (render-side systems the server still runs); a server that spawns
its models' skeletons and collision without their meshes is the next saving, after which
threads (§10).

**P8, a headless server's shapes not drawn (2026-11-29).** Each shape a headless game
spawns loses its mesh and material once its bounds are known (`headless_draw::strip`,
after `VisibilitySystems::CalculateBounds`): the entity, its transform, its reference and
its bounds stay, so scripts, animations and doors act on it as before, and collision is
the physics' own, read from the models' data. Kept whole: the shapes an actor's bounds
may come from (`ActorBoundsCandidate`: hit volumes and blocking are sized from them),
skinned shapes, a held weapon's, and a shape with no reference. [observed 2026-11-29, the
same 5-bot test: about 4,800 shapes stripped, about 4,900 meshes left (actors' and
unreferenced); the server's processor time a frame steady 3.4-3.9 ms (was 4.4-4.9), the
window after the areas came in 5.1 ms (was 17.8), the wall-clock frame 22 ms on average
(was 34); material specialisation from 1.2-1.4 ms to about 0.5 ms; NPCs still fought the
bots.] What a frame spends now is the game itself: the characters' physics, the AI, the
scripts and transform propagation. Threads (§10) are next where those grow with players.

**Player-hosted co-op removed (2026-11-29/30).** The owner chose the online server as the
one multiplayer game: split screen (`split.rs`, its half-screen interface, second
listener, draw-distance profile and settings row), a player's own hosting (lobby codes,
UPnP, Steam routes, the host's restarts across loads, a guest's save chosen to join,
`--host` without `--server`), a guest's own game kept and saved while visiting, the
all-down reload and the co-op smoke scenarios went. Joining is the main menu's Join
Server (an address; the game starts again in the world joined to it, `JoinRun`) or
`--join`. Protocol 156.

**P4, more players (2026-11-30).** Player ids stay one byte [design: 150 players, the
target, fit; ids of two bytes would change every message and the game's maps for room
not needed yet]: a server takes up to `--max-players` (150 by default, at most 250,
`nvf_coop::net::MAX_GUESTS`); one more is told it is full. The host's names go in pages
(`NAMES_PAGE`, 24 a packet) and are the roster: a guest keeps every player on it present,
heard or not. Interest: the server works out twice a second who hears whom
(`coop::share_interest`: the same place within `HEARING`, 9000 units, as far as the NPCs'
changes reach) and the link passes a player's state, look and animations on only to
those (`Session::set_interest`); every player hears the server. A guest draws another
player only while it hears it (`OUT_OF_HEARING`, 2 s). Each guest's replication sends
the server's NPCs near it alone (`replication::npc_near`: its interior, or its worldspace
within `REACH`). The load test's light bots: `nvf-coop`'s `netbot` binary, many players on
the wire with no game each (a headless game as a bot takes 2 GB), each walking a circle
at its spot on a grid round Goodsprings. Protocol 157. Left for later: effects and NPC
lines still go to every player; `far_combat` loops over every player for each NPC it
fights away.

**P8, moves checked against walls; the areas looked up at once (2026-11-30).** A
player's move the speed check takes is still refused when it goes through a wall of the
server's own collision in that player's area (`authority::through_wall`: a ray at chest
height from where the player last was right, in its area's physics space, against the
solid layers alone, static, trees, invisible walls and collision boxes; doors, clutter
and props left out, as the server's copies of those may stand otherwise; where the
server has no collision loaded nothing is in the way). Refused for `PULL_AFTER` on end,
the player is pulled back as for a rush (§24). This is the server's half of §18.2's
prediction: a client still moves at once and sends where it is; the server checks it
with its own physics and puts it back when it went where it cannot; inputs replayed
from the server's answer are left until a client sends its inputs (§18.2). The
residents simulated round the players are found with one index of every player's area
(`residents::AreaIndex`) rather than a walk over every area for each resident.
Threads (§10) wait for the measurement with many bots: where the time goes then.

**P6, lag compensation and no dupes through the server's moves (2026-11-30).** A hit's
reach or range is judged against where its target stood over the last `LAG_BACK` (0.2 s,
§18.2) as well as now: the server notes its NPCs' places each 50 ms
(`Authority::note_npcs`), a player's come from its last states. And each player has a
ledger (`characters::Ledger`): its item counts as last kept or sent, and the server's own
moves of its items since (a put in or a take from a shared container, an item picked up
from the ground). A character sent with more of an item the server took from it than
the ledger leaves is kept with the excess taken off, logged and in the audit: a put in a
container with the same item still in the inventory is one item, not two. Not yet: the
server's own inventories (bartering and crafting still run in the client's game, whose
copy decides what it gained there).

**G, a server with no player of its own: first step (2026-11-30).** `--no-ghost` takes the
server's 0x14 out of the world (disabled: no actor sees, fights or meets it) and makes a
shared script's `player` with no subject name nobody (`Game::no_player`,
`Game::as_subject`: the empty reference, a call on it skipped; counted, the count logged
every minute it grows). Two of G's done-when hold with it; left: cells loaded round the
players only (the server's camera still sets where the world loads round its start
place: `world::stream`, the physics' own ring and the script cells, as §20's map says)
and then the ghost's entity and its `Player` gone. Off by default until measured.

**G, second step: the world round the players only (2026-11-30).** With `--no-ghost`,
once the start's cells are in (`Streamer::settled`), the server draws and reads ahead no
cells round its own place, only its players' squares (`world::stream`), and the cells
loaded for the scripts are its players' only (`Game::set_no_player`: no own cells, the
players' `coop_cells` loaded alone; a test in `personal_quests.rs`). So the start place's
residents think, fight and run their scripts only while a player is there. What stays of
the ghost: its entity and `Player` (about twenty systems read them), its physics' own
3 x 3 ring of collision (so it stands, out of the world, on ground), and its place as
the physics' space 0 and the stand-ins' first cell. Taking those out is a refactor for its
own step, worth it only if a profile shows them [design].

**G done: no ghost, a start place (2026-11-30).** The owner gave up the ghost as an idea:
"we have a server". There is no `--ghost` or `--no-ghost` and no settings key: a server
has no player, always. What the engine still keeps (the player reference 0x14, `Player`
and `Location`, which about twenty systems read) is on a server only its **start place**
(`StartPlace`: `--cell`, `--load`), used to start the world, and nothing after:
- **Cells** run round the connected players only: the drawn squares (`world::stream`,
  the start's ring only until the start is in), the scripts' cells (`Game::set_no_player`),
  the physics (`nvf_play::no_own_player`: `cells::plan_round_others`, no cell loaded under
  0x14, its character held where it stands and no block for the actors, as when the
  player sits on furniture), and so the AI's high process (the drawn squares and the
  players' areas, `residents::process_levels`).
- **Events** come from a player: a trigger is set off by a player's actor, the block run
  with that player as the subject (`player` is its actor, `OnTriggerEnter player` is for
  it; `script_trigger`); 0x14 sets off nothing. A shared script's `player` with no subject
  is nobody (`Game::as_subject`). The compass's map-marker discovery runs for no one.
- **No player, no place**: nothing falls back to the start place. A player respawning with
  no spawn point comes back where it fell (`coop::life::spawn_at`); a player the server
  placed nowhere on joining stays where its own game started it (`coop::rejoin`); a
  client's own respawn is never "by the server" (`net::more_flag::SERVER`, the old
  `GHOST` bit, now saying only that the state is a server's); a stand-in whose square has
  no cell keeps the one it had.
- **Seen**: the `cells` command lists each player's cell and the start place's, whether
  each runs for the scripts, is drawn and has physics, and says `idle`, `runs: a player is
  near it` or `RUNS WITH NO PLAYER NEAR IT` for the start place; the status line carries
  `start_place_active` (the window: Start place running).

**P8, where 50 players apart spend the frame (2026-11-30).** The span profile with 50
light bots on a grid four cells apart (50 areas, about 860 script cells) [observed]: a
frame of 310-470 ms, of which `nav::find_path` 225-395 ms (75-85 %), inside `ai::think`;
only 10-15 path searches a frame, each 20-30 ms: a search that finds no way expanded up
to `max_expanded` (400,000 triangles a leg, up to 16 door routes) of a navmesh that spans
every player's area. The characters' physics took about 20 ms, the scripts about 11.
So threads were not the first answer: an online server now caps a path's leg at 40,000
triangles (`fnv_nav::path::set_search_cap`, main.rs `SERVER_PATH_CAP`; a 5 x 5 cells
area's navmesh is a few tens of thousands), and a search that finds no way gives up there.
Solo and co-op keep 400,000.

**§18.2, movement predicted and reconciled (2026-11-30, `--predict`).** A server started
with `--predict` says so in its state (`more_flag::PREDICT`); its players keep each
physics step's controller input and where it left the feet (`nvf_play::phys::MoveLog`),
run their physics at 60 steps a second (the server's), and send the newest steps with each
state (`Msg::Inputs`, kind 11, the twelve newest, so a lost packet loses none). The server
runs them with the same controller in the player's area's physics space, on a character
of its own for that player (`PhysState::remote`, apart from the NPCs), each asked speed
held to `MAX_SPEED`, and holds the player's stand-in where it stands (`coop::predict`);
every 0.1 s it answers with where the run put the player and up to which step
(`Msg::MoveAck`, kind 24). A client whose own step of that number parts from the answer
by more than 32 units takes the server's feet and runs its steps since again. A jump the
steps do not explain (another place, more than `TELEPORT`) puts the server's character
where the state says. A player that sends no steps (a bot, an older game) stands where its
state says, checked as before. Left: a small difference pulled in over a few frames (it
stands until the next answer), and the client's tweaks and perks that change its speed or
jump, which the server does not know. Protocol 158.

**P6, barter and crafting made by the server (2026-11-30, `coop::trade`).** An online
server's player asks the server for an accepted barter (`repl::Trade::Barter`, reliable
item kind 10: merchant, its goods' container, items sold and bought, caps paid) and for a
recipe made (`Trade::Craft`); its game moves nothing until the answer (`Done`: moved as
the menu would have, `nvf_play::menu::model::settle`; `Refused`: the menu or the corner
says why, our own words). The menu takes no command but closing while it waits. The server
makes a barter when the player's actor is within reach of the merchant, the goods are in
the container its own world gives the merchant, that container holds what is bought and
the caps it pays, and the caps paid are within a bound (at most 1.25 times the value sold
plus a cap a unit, less half the value bought) [design]; it moves the goods and caps in
the merchant's container (kept in the database like a shared container's) and the
player's side in its ledger. A recipe is made when the server's data has it with the same
ingredients and outputs. The player's own side short of its ledger is logged and audited
("unverified"), not refused: what its game gained alone (a body's loot, a reward) is not
in the ledger yet. Left: the menu lists the client's roll of the goods, not the server's;
condition and mods; the recipe's skill and the Barter skill's own prices.

**P8, calm actors and actors at rest (2026-11-30).** The profile of 50 spread bots after
the path cap [observed]: a frame of about 120 ms, the AI about 49 ms (path searches 36:
about 90 a second, nearly half finding no way), the physics about 45 (some 430 actor moves
a frame, at 7.6 physics steps a frame catching up the long frame), the scripts about 10.
So on a server a calm high-process actor (not alert, fighting, searching or talking) is
updated one frame in three, in its turn, for the time owed (`fnv_ai::Ai::calm_frames`;
a limit in seconds left nothing out once the frames grew longer than it), and an actor
standing still on the ground is left out of the physics steps until it is asked to move
(`nvf_play::phys::NPCS_REST`). `NVF_SERVER_CALM_FRAMES=1` turns both off. Measured
[observed]: with the bots fought almost everywhere (the usual load test) 108-129 ms, as
before (fighting actors keep every update); with the bots unseen
(`NVF_SERVER_TEST_UNSEEN`, a test aid: the players are ghosts) 55 ms against 62 ms
without, `ai::think` 3.6 ms against 6.4. And what only a player at the screen needs does
not run on a server (`nvf_play::own_player`: the weapon lowered at a wall, the compass,
real-time VATS, the crosshair's activation target; `NVF_SERVER_KEEP_PLAYER_SYSTEMS`
keeps them): about 10 ms of span time, 2-5 ms of the frame (they ran beside others).

**Co-op's notes and map marks off online (2026-12-01).** The owner: an online player
needs none of co-op's notes about the others, nor their marks on the map. On a client of
an online server (the host's state carries `net::more_flag::SERVER`) the corner says
nothing of another player joining, leaving, losing connection or reconnecting, going down
or getting back up (`coop::take_events`, `coop::downed_body`; the log keeps them), nor "Joined
the host's game as player N": that note now waits for the host's first state
(`Coop::welcome_note`) and is a co-op host's only. The client's own link reads "Lost the
server: reconnecting" / "Reconnected to the server". The other players are no longer
drawn on the Pip-Boy's world and local maps nor on the glance's map
(`pipboy::glance::Mate::on_map`, false for a server's players); the Friends list keeps
them. Co-op (a player's game as host) is unchanged.

**§18.2, a door no longer puts a predicting player in the grey (2026-12-01).** The owner's
online test of 2026-12-01 (`predict = on`): going into any building showed an empty grey
room for a moment and the player fell, until the fall rule put it back where it last
stood. [hypothesis, from the code: not yet seen in a log] The server's answer to a step
taken before the door (or to one taken after it, run by the server before it heard of
the door, in the place left) still reached the client; parted from the client's own step
by more than `OFF_BY`, it was taken: the character put at the outside's coordinates
inside the interior, under nothing. Now a placement the steps do not explain (a door, a
fast travel, a script's move: `PhysState::place_player`, `arrive_player`) forgets the
steps before it (`MoveLog::jumped`), so an answer to one of them finds no step and is
left; and an answer carries the place the server ran it in (`MoveAck::place`, protocol
159): the client takes one only in its own place and no farther than
`authority::TELEPORT` from its own step (`predict::takes`; one left is logged,
`predict: the server's answer to step ... not taken`).

**Server authority, stage 0 built 2026-12-01.** The owner approved a plan in five stages
(0 to 4) that makes the server the keeper of each player's character rather than the
player's game. Stage 0 lays the ground and changes nothing a player sees [design]:

- **A log-in gate** (`coop::gate`): until a player is logged in to an account, an online
  server takes from it only the link's own messages, its presence and movement (joining,
  losing and regaining the link, leaving, its name, state, look and steps: the server
  places and checks the player's actor from them, and nothing is gained through them) and
  its account's (log in, register, a new character's sheet). Everything else (chat, an
  item dropped or picked up, a shared container, barter and crafting, death and respawn,
  a shot or hit, an unlock, a door, table games, progress and a character's parts) is
  dropped and logged at most once a second a player (`gate: player N is logged in to no
  account: K message(s) dropped (...)`). One table (`gate::class`) decides for every
  system, in the one place the server takes its link's events.
- **The character on the stand-in**: `CoopPlayer::put_on_actor` / `copy_of_actor`
  (`fnv_game::coop`) put a character on, and copy it from, any actor of the world;
  `put_on_game` / `copy_of_player` are them on `0x14` with the player's character. A
  character the server reads back or is sent is put on the player's stand-in actor
  (`coop.peers[id].actor`) once that exists, keeping the stand-in's own place, base,
  flags, AI off, sneaking and a test's ghost. Checked by a unit test on an actor that is
  not `0x14` [observed: `fnv_game::coop_actor_tests`]: the inventory (worn and damaged
  items), the actor values (`Game::extra`: health damage, values, factions) and the
  effects go on and come back unchanged, the effects aimed at the stand-in and written
  back aimed at the player. Not on it: the level, XP, perks, skills, name and look
  (`Character`): they live in the game's own `PlayerState` only, which a stand-in has
  none of, so the server keeps them beside it (`characters::Kept::last`) [observed:
  `fnv_game::coop`].
- **Field ownership** (`coop::ownership::OWNERS`): inventory, actor values (karma among
  them), effects, level and XP, S.P.E.C.I.A.L./skills/perks, karma and reputation
  (reputation is the shared game's, not a character's), position, and the rest, each
  owned by the server or the client. Stage 0: all the client's but the position (the
  server's already, `coop::authority`). A character a client sends is kept with the
  server's parts from its stand-in (`ownership::compose`), and the stand-in then takes
  the client's parts, so it is always current. The later stages move a part at a time.
- **The server saves itself** from the stand-ins: every minute, as a player leaves (its
  stand-in read before it goes) and as the server stops, each held to the player's ledger
  as a client's character is, audited `save-server`.
- **Protocol 160**: the version is two bytes (little-endian; the encryption layer's
  header too, which now drops another version's packets), and `Progress::CharSync`
  (tag 20, the server's whole copy in parts, as `CharacterPart`) and `Progress::CharDelta`
  (tag 21: item counts by form, at most 64, health and XP when changed) are read and
  written, not yet sent: stage 1 sends them.

Left for stage 1 and after: the server sends its copy and the client takes it, then the
parts move to the server one by one. To watch [hypothesis]: the effects on a stand-in now
run in the server's world (an aid item's timer, an ability's condition) between a
client's sends; a hit on a stand-in is unchanged (its player's game takes it with its own
armour, `nvf_play::combat`).

**Server authority, stage 1 built 2026-12-01: the items are the server's.** The
inventory (caps are an item) is now owned by the server (`coop::ownership::OWNERS`): the
player's stand-in's inventory is the truth, a character a client sends keeps the
stand-in's items, and the server's own saves write them [design].

- **The server's moves go on the stand-in** (`characters::Kept::moved`, applied each
  frame; while the kept character is not on its stand-in yet, on that character): a put
  in or a take from a shared container or body (`coop::stash`), an item picked up or
  dropped (`replication`; a drop now counts too), barter and crafting (`coop::trade`), the
  starting kit at first join and respawn (`coop::life`), an event's reward and its caps.
  A script's `player.AddItem`/`RemoveItem` (the `give` command, a personal quest) acts on
  the stand-in already [observed: `fnv_game::game` queues `PlayerChange` from the
  stand-in's `ItemAdded`/`ItemRemoved`], so it is not counted twice. The player's game
  still makes these moves itself as before; the server does not send them again.
- **NPC bodies** were shared containers already: a body's loot menu is
  `menu::model::Mode::Container(body)`, which `coop::stash` takes to the server's world
  [observed: `nvf_play::menu::model`; `coop::stash` module notes, P7]. Nothing new was
  needed; a body's dropped weapon beside it is a loose item (`Loose::Took`).
- **The client tells its own uses** (`coop::holdings::Tracker`): four times a second it
  compares its items with the last look; a fall waits a second, the part a server move
  explains is left out (a put in a container or its body, a drop, a barter's sold items
  and paid caps, a recipe's ingredients once the server says Done, an item the server
  gave back or a script took), and the rest goes as an intent (`net::Progress::Intents`,
  protocol 161): used (ALCH, BOOK, INGR) or spent (anything else: ammunition, a thrown
  grenade or mine). Putting an item on or off and a worn item's condition falling go too.
  A rise is never told. Every 5 s, with nothing waiting, it sends its inventory's
  checksum (`net::Progress::InvCheck`, `net::inventory_sum`: FNV-1a of form and count).
  The client's own paths were not intercepted one by one (an aid item's use, a shot):
  the comparison finds them all, which is the minimal working form the brief allowed.
- **The server checks them** (`characters::server_holdings`): an intent is taken on the
  stand-in only when it holds the item (`holdings::apply`); an aid item's use by the
  game's rules (`Game::consume` on the stand-in: its effects there; the client keeps its
  own, the player's health is stage 2). One it cannot take is logged, audited
  `refused-intent` and answered with the server's count of that item
  (`Progress::CharDelta`, now absolute counts, so one taken twice harms nothing). A
  checksum is compared once the intents before it are in; two in a row that part from
  the stand-in's are answered with the whole inventory (`Progress::CharSync`, counts by
  form; audited `sync`), which the client takes as it is
  (`holdings::take_counts`).
- **Worn items** (`PlayerState::weapon`, `worn`) the stand-in does not hold are logged
  once a player and form and never put on it (the stand-in wears only what an intent
  equipped on an item it holds). **Shots**: 20 attacks or more between checksums with no
  ammunition spent are logged [design: log only; a melee or thrown weapon spends none, and
  spending more than the shots explain gains nothing].
- **Condition**: only a fall is taken; a repair raising it is not made on the server
  (not built: the repair menu is the client's), so a repaired item reads worn again after
  the next sync.
- **Barter and crafting** refuse a player short of what it sells, the caps it pays or a
  recipe's ingredients ("You do not have that", audited `refused`); "unverified" is gone.
- **The ledger of P6 is gone** (`Ledger`, `clamp_to_ledger`, `ledger_count`): it held a
  client's sent counts to the server's moves; with the stand-in the truth a client's
  counts are never taken, so a check of them would only repeat the checksum.
- **Test aid**: `NVF_COOP_TEST_FORGE=items:<hex form>:<count>` makes a client add the
  item to itself alone 10 s after its character is known; the server's checksums part
  twice and its sync takes it back (log `holdings: ...`).
- **Harvests asked of the server** (2026-12-01, protocol 162): a plant in New Vegas is
  an activator whose OnActivate script gives the ingredient (`player.AddItem`); a client's
  game runs its own OnActivate blocks (`fnv_game::coop::host_runs_script_of` leaves them
  to it), so the item was its game's alone and the next sync would take it back. Now a
  rise in the client's items within 2 s of its player's activation of an activator (ACTI)
  whose script can give that item (`fnv_game::coop::script_adds_item`: an AddItem names
  it, or a leveled list) is asked of the server (`net::Progress::Gain`): the server gives
  it on the stand-in when the reference is an activator whose script can give it, within
  reach of the stand-in, at most 10 at once and not harvested by any player in the last
  30 minutes [design: the plant's own regrowth is its script's, run only in the harvesting
  player's game]; else it answers with its count (audited `gain` / `refused-gain`).
  Still the client's game's alone, and so taken back by a sync [observed: code; to see in
  the live check]: an item a consumed aid item's effect script gives (an empty bottle),
  a pickpocketed NPC's item (the steal menu is left out of `coop::stash`), a table game's
  winnings in chips, an item another kind of reference's OnActivate script gives (a
  container's or a door's), and a weapon mod put on a weapon (the mod item's fall is
  told; the weapon's mods are not in the server's counts).

Not yet, and to watch [hypothesis until the live check]: a new character's first copy is
its game's (its sheet was checked, `coop::creation`); a path that gives a client an item
the server does not know of (a client-side script's AddItem, an activator's harvest) is
taken back by the next sync, which would lose a legitimate item; between a client's use
and its intent arriving (about 1 s) a checksum can part once, so a sync takes two partings
in a row; item conditions and mods are not in a sync (counts only); the stand-in's
equipped flags follow the intents only. The CharDelta for the server's own moves was
left out on purpose: the client already makes them itself, so a count sent on top would
race with its own (absolute counts cannot tell which came first).

**Server authority, stage 2 built 2026-12-01: health, damage and death are the
server's.** Owners (`coop::ownership::OWNERS`): a new part, `Health` (the damage of
Health and of the limb conditions, dead, unconscious), and `Effects` are the server's;
the rest of the actor values (`Values`: karma, radiation, factions, SetActorValue's) stay
the client's [design: they change by the client's own progression and its world (karma
from a script's PlayerChange, rads), which the server does not run yet; moving them
whole would lose those]. Of the effects, the server's are those of what was taken and
what hit (aid items, poison, a hit's effects); the abilities of perks and traits and the
worn items' enchantments stay the client's until the perks move (stage 3) [design]. The
protocol is 163.

- **A hit on a player** (an NPC's, or another player's in PvP: both reach the server as a
  hit on the player's stand-in, `CombatStats::coop_hits`) has its armour step taken by the
  server on the stand-in: `nvf_play::combat::armoured_damage` (the old client-side step,
  made a function of any target): `damage::through_armour` with the attacker's side
  (`RelayedHit::armour`) against the stand-in's worn armour (its inventory is the
  server's, stage 1), resistances and DT/DR values; DT and DR off the damage for a far
  fight's hit. The stand-in's health takes it (`holdings::hurt_stand_in`), and the
  player's game is sent the damage as it is (`RelayedHit::taken`, the hit's armour byte
  2), which it applies without its own armour. [observed: code] The armour step on a
  stand-in reads the NPC tweaks (`npc_dt_ignores_condition`), being no `0x14`.
- **Healing** is the server's too: an aid item's use is taken on the stand-in by the
  game's rules (stage 1, `Game::consume`), so its effects heal the stand-in in the
  server's world [hypothesis: that the effects tick on a stand-in like on any loaded
  actor; to see in the live check]. Every 5 s, with the inventory's checksum, the
  server compares the player's health as its state shows it (percent) with the
  stand-in's; two that part by more than 5 points in a row are answered with the
  server's health (`CharDelta::health`), which the client sets as its own.
- **Damage only the client sees** (a fall, drowning, a trap, fire): a fall in the
  client's health that no server hit explains (the hits it was sent with `taken` are
  counted out, `Tracker::health_excuse`) goes as `Progress::Hurt` (cause
  `hurt::WORLD`: the causes are not told apart yet), at most 500 a message (more is
  logged and taken as 500); the server takes it off the stand-in, a loss only. A rise is
  never told.
- **Death is the server's word** (`coop::life`): a stand-in whose health is gone dies;
  the server places the body, moves into it all the stand-in carried but the Pip-Boy,
  non-playable and quest items, keeps it in the database as a container and sends
  `Life::Body`. The client dies if it has not and takes the same items out of its own
  inventory (counted out of its uses, `excuse`). `Life::Fell` is now a hint only (logged
  while the server's character lives). A respawn is taken only from a player the server
  holds dead; the stand-in comes back whole (`holdings::heal_whole`) with the starting
  kit on it.
- **Test aid**: `NVF_COOP_TEST_FORGE=god` keeps the client's health whole and tells no
  hurt, as a cheat would; the server still counts the hits and kills it.

Not yet [design]: limb damage and crippling on the server (a hit's limb part is applied
by the client as before); perks that change damage taken (they are the client's until
stage 3); hurts told apart by cause, and a bound in time rather than per message; the
radiation and the other actor values; a god's test that also stops hits on the
client's side (it only restores health there).

**Server authority, stage 3 built 2026-12-01: the progression is the server's.** Owners
(`coop::ownership::OWNERS`): the level and XP, S.P.E.C.I.A.L., skills, perks and traits,
karma, every other actor value and every effect (the perks' abilities, worn items'
enchantments) are the server's; the character (`fnv_game::coop::Character`) lives in the
server's copy (`characters::Kept::last`), a stand-in having no `PlayerState`. Left the
client's: the rest of the character (name, look, notes, statistics, Caravan) and the
needs (radiation, dehydration, hunger, sleep: `ownership::NEEDS`), which the client's
world runs [design: until the server runs a player's surroundings' radiation and the
Hardcore needs]. Protocol 164.

- **The game's own rules, on the server's `0x14`**: the rules are written for the game's
  own player, so the server puts the character on its `0x14` for a call and puts its own
  back after (`CoopPlayer::as_player`, `fnv_game::coop_rules`): the level-up menu's
  sheets (`levelup::SkillSheet`, `PerkSheet`, `points_for`), the perks' requirements, the
  experience perks (`experience::award`), karma (`Game::change_karma`). Nothing was
  written anew.
- **XP and karma**: the server's own events give them on its copy with the perks, as the
  player's game does: kill credit (its XP and karma), an event's reward, a script's
  change (`Kept::earned`, from the messages it sends the player). The player's game still
  adds them itself; what is kept is the server's.
- **Level-up**: the client's menu Done is asked of the server (`Progress::LevelUp`, the
  level, each skill's gain and the perks taken, `coop_rules::LevelUpChoice`); the server
  takes it only when it is the next level, earned by the XP it holds and under the cap,
  with the skill points the menu gives (Intelligence, Educated...) all spent and no skill
  past its most, and the perks due each one the menu offers (`take_level_up`). A perk
  whose rank sets a quest stage (Intense Training) gives one attribute point, which the
  client's raise of an attribute by one (`Progress::Special`) spends (`raise_special`);
  the stage itself is the player's game's to run. One refused is audited
  `refused-progress` and answered with the server's whole character
  (`Progress::CharSync` now carries the character and its attributes with the items),
  which the client takes as it is. A character a client sends whose level, perks, skill
  points or attributes part from the server's is answered the same way (audited
  `parted`).
- **Books**: a skill book's use is taken on the stand-in and its skill raised there by
  the game's rules (`Game::read_book`).
- **A use's gain**: a rise that follows a use of an ingestible whose effects' scripts can
  give that item (an empty bottle, `fnv_game::coop::use_gives_item`) is asked of the
  server (`Progress::Gain` naming the item used); the server gives it when the player
  used that item in the last 10 s. No engine rule of its own gives a bottle [observed:
  no such code in `fnv_game::aid`].
- **The stand-in is a player** in the armour step (the NPC tweaks
  `npc_dt_ignores_condition` / `npc_dr_ignores_condition` no longer touch it); its DT and
  DR values come from its abilities, which are now the server's.
- **Characters kept before** (schema 5, `characters.rev`, `nvf_store::CHARACTER_REV`):
  one of rev 0 is checked by the rules at its first load (`coop_rules::suspect`: the
  level against the XP and the cap, the attributes against 1-10 and 40 plus Intense
  Training's, the skill points spent against what the levels gave at today's
  Intelligence, the perks against the level), never changed; what does not fit is
  audited `suspect` and listed by the console's and the window's `suspects`. Saved
  again, it is rev 1. Before a database of an older schema is opened, it is copied beside
  itself as `server.sqlite3.bak-<YYYY-MM-DD>` (its write-ahead log too).
- **Test aid**: `NVF_COOP_TEST_FORGE=level:<n>` makes a client take level `n` and every
  attribute 10 by itself 10 s after its character is known; its next character sent
  parts from the server's, which sends its own.

Not yet [design]: perks that change the damage a player takes (the target's entry
points need the character on `0x14`, which a hit's armour step does not swap in);
implants (a doctor's dialogue runs on the server, `remote_talk`, so a purchase there would
already be the server's; whether the implant's perk lands on the server's character there
is to see in the live check); Almost Perfect and other perks whose stage scripts set
attributes; reputation (the shared game's, not a character's); a level-up refused while
its menu's answer is on the way may make the menu open again.

**Server authority, stage 4 built 2026-12-01: a client's character is a report, not a
save.**

- **What a client sends.** The client still sends its whole character
  (`Progress::CharacterPart`, every minute and as it leaves), and the server takes from
  it strictly the parts the client owns (`coop::ownership::compose`: name, look, notes,
  statistics, Caravan, the needs); every other part comes from the server's copy. A
  separate message with only the client's parts was weighed and not made [design]: it
  would be a second path to the same table, while the whole character lets the server
  see where the client parts from it. A difference in the server's parts is logged and
  audited: progression `parted` (answered with the server's character, stage 3), items
  `items-parted` (more of an item than the server holds; not taken, and the checksums
  sync it, stage 1). Protocol unchanged (164).
- **The client's own copy on disk** is its own game's save (`nvf_play::save::KeepSolo`,
  the guest's own world): what it shows when it plays alone. The server never reads it;
  joining, the character comes from the server's database, and nothing the client holds
  becomes the server's but through the checks of stages 1-3.
- **Smoke tests**: the smoke runner starts one game at a time (`tools/smoke`), and every
  check here needs a server and at least one client (two processes on a link), so none
  is a scenario [design: a two-process runner is its own work]. The manual check, with
  the server window or `nvforever --server --server-config server.toml` and a client
  (`--play --join 127.0.0.1 --account <name>`, password in `NVF_ACCOUNT_PASSWORD`), each
  with `--data`:
  1. Log in: the server log `accounts: player N logged in as <name>`; before it, `gate: player N is
     logged in to no account: ... dropped`.
  2. Pick up an item from the ground: `replication: player N took ...`, no `holdings:
     ... part from the server's` after it.
  3. Barter selling an item not held (with `NVF_COOP_TEST_FORGE=items:<form>:1` the client
     holds one the server does not): `trade: ... the server holds 0: refused`.
  4. Death to an NPC with `NVF_COOP_TEST_FORGE=god` on the client: `life: <name> died ...
     (the server's word): its body is ..., N stacks in it`; on the client `life: the
     server says this player died`.
  5. `NVF_COOP_TEST_FORGE=items:<form>:<n>`: `holdings: <name>'s items part from the
     server's twice in a row: the server's are sent`; `level:<n>`: `characters: <name>'s
     character parts from the server's (level ...)`.

**The live check of the server authority, 2026-12-01** [observed: a `--release` server
and three headless clients (`--play --headless --join`, each with an account and
`NVF_COOP_TEST_SHEET`), every run with `--data` and `NVF_REPORTS=0`, homes of their own]:
- Log-in: `accounts: player N registered and logged in as ...`; before it the gate
  dropped one client's table-game message.
- `NVF_COOP_TEST_FORGE=items:00015169:5`: two checksums parted, the server's items were
  sent and the client took the five Stimpaks back off (`1 changed here [(86377, -5)]`).
- `god` beside the scorpions: the stand-in's health ran out on the server, `life: Bob
  died ... (the server's word)`, the client died too and its things went to the body.
- `level:20`: the next character sent parted, the server's (level none) was taken.
- Restart: the same character came back where it was. A database of schema 4 was copied
  to `server.sqlite3.bak-2026-12-01` before its schema moved on; a character of rev 0
  with level 30 and 10 XP was found suspect (`suspects`: "level 30 with 10 XP, which
  needs 66700") and kept as it was.
- Fixed by it: a fall of the most health (a synced Endurance) was told as a hurt and
  killed a stand-in (a hurt is now the damage's rise, not the health's fall); the Fists
  (`0x000001F4`) in hand were logged as a worn item not held; a dead stand-in's health
  was answered every 5 s.
- Not seen live (no client drives a menu or a harvest headless): a harvest, a barter
  short of items, a skill book, an honest level-up. Their rules have unit tests; they are
  for the owner's next playtest.
- **30 against 60 frames a second** (30 network bots, the bots' own share of the CPU
  apart): at `tick-hz 60` the frame 17.1 ms (worst 17.8), 58.6 frames a second, the
  server process 11 % of one core; at 30 the frame 33.6 ms, 30 frames a second, 6 %. The
  frame is the pace in both (its work is under the budget with light bots); 30 halves the
  processor time.

**P8, failed path searches remembered (2026-12-02).** The owner took performance up again.
The searches' own counts first (`fnv_nav::path::probe`, a `nav-counts:` line beside
`ai-counts:` with `NVF_PLAY_TEST_PROFILE_COUNTS`: searches by outcome, their time, those
made only to explain a failure, and failures of the same start and goal triangles and
parameters asked again within 5 s). [observed 2026-12-02, one 12-thread machine, a
`--features profile` build, a headless server unpaced (`NVF_SERVER_HZ=0`) with 50
netbots 16,384 units apart (`bots 50 200 16384`), 15 s windows once their areas were
in: about 90 searches a second, about half finding no way; the searches 3.2-5.4 s of
each 15 s, 99.8 % of it in failures and 96-97 % in failures asked again; none made to
explain a failure (`why_unreachable`'s search did not run: the failures were not
packages' walks). The frame 72-108 ms, `nav::find_path` 16-38 ms of it, `residents::drive`
26-52.] So:
- **A failure is remembered** (`fnv_nav::path::set_failure_memory`, main.rs
  `SERVER_PATH_FAILURE_SECONDS`, 5 s; an online server only): a search that found no
  way (no route, or the cap reached) gives the same answer at once while asked again
  with the same start and goal triangles and the same parameters (every field of
  `PathParams`, `fingerprint`), and any change of the graph that a path may notice
  forgets every failure (`NavGraph::changed`: the areas worked out again, a door's lock
  or presence, a navmesh switched, the doors that open in place, an obstacle). Solo
  games remember nothing. A unit test (`a_failure_remembered_holds_until_the_graph_changes`).
- **A\* keeps its nodes in arrays** (`path::Scratch`, one per thread, a stamp telling
  this search's nodes) rather than a map from triangle to node; the same nodes in the
  same order, so the same paths (the nav and AI tests unchanged). For solo games too.
- Not done, by the numbers: the searches made to explain a failure (none ran), and a
  budget of searches a frame (what is left of the searches is about 1 % of the frame).

[observed 2026-12-02, the same test after: the searches 0.07-0.34 s of each 15 s (from
3.2-5.4), 650-1,860 answers a window from a failure remembered; the frame 49-60 ms (from
72-108), `residents::drive` 10-13 ms (from 26-52), `nav::find_path` out of the costliest
spans; 50 bots joined.] What a frame spends now is the characters' physics
(`cast_shape` and `move_shape` 12-18 ms, `detect_grounded_status_and_apply_friction`
7-11, `phys::npc_plan` 5-8, `phys::query_refresh` 5-8), the AI's own 8-11 and the
scripts' 8: the physics is the next measurement.

## 26. Server tools: settings file, commands, window

The owner asked (2026-11-30) for a server that is easier to run: its settings in a file,
commands to spawn bots, items and NPCs, and a window with its statistics and players in
place of a console.

- **Settings file** (`--server-config <file>`, `engine/nvforever/src/server_config.rs`;
  the template `tools/online/server.toml`): `key = value` lines, each an option of the
  server's command line (`port` is `--host`'s), added before the command line is parsed;
  what the command line gives itself wins. A file's path is relative to the settings
  file; a switch is on with `true`/`on`/`yes`/`1`. An unknown key is an error with its
  line number, so a typo is not silently ignored.
- **Frames a second** (`tick-hz`, `--tick-hz`, 2026-12-01): the owner asked to try a
  server at 30 frames a second rather than 60. An online server now runs at 30 by default
  (1 to 240; `NVF_SERVER_HZ`, the load test's aid, wins over it and is said at start);
  the world's simulation, scripts, AI and network rounds go with the frame, the physics
  keeps its fixed steps (two a frame at 30, within its catch-up of a quarter second), so a
  predicting server's run of a player's steps is unchanged. Players' games are not
  touched. [design] Whether 30 holds up (the frame time in `NVF-STATUS` with netbots, 60
  against 30) is measured in the live check at the end of the server-authority work.
- **Commands** (`coop::admin`): one a line on the server's standard input, at its console
  or from the window. `help` lists them: `status`, `players`, `say`, `tell`, `kick`,
  `give <player> <item> [count]` (as the server's script would: `player.AddItem` with the
  player as the subject, so the item goes to the player's game, and into its ledger),
  `spawn <form> [count] [at <player>]` (`player.PlaceAtMe` beside the player), `run [on
  <player>] <script line>`, `time <hour>`, `bots <count> [seconds] [spacing]` (light
  network bots, `netbot.exe` beside the server, each a process the server stops with
  `bots stop` or when it ends), `save` (a snapshot now), `suspects` (characters kept
  before whose progression the rules do not fit, §25 stage 3; a button in the window too)
  and `stop`. A player is named by
  its number or the start of its name; a form by its Editor ID or hex FormID. Answers are
  `NVF-REPLY` lines; `kick` sends the host's goodbye to that player alone
  (`net::Session::kick`).
- **Status**: an `NVF-STATUS` line of JSON every second: uptime, frame time and rate,
  players (name, place in words, traffic each way), NPCs known, script cells, the game's
  day and hour, memory, traffic, bots, the drawn squares and physics cells, and whether
  the start place runs.
- **Window** (`crates/nvf-server`, `nvf-server.exe` beside `nvforever.exe`, egui as the
  launcher): starts the server with `server.toml` beside it (or the file named on its
  command line) and `home-server` beside that as its home, with no console of its own;
  shows the status on the left, the players (pick one, kick) and the log (a filter,
  warnings and errors only) in tabs, the answers and a command line (history with the
  arrows) below, and quick commands (bots, say, give and spawn for the picked player).
  Closing it stops the server (`stop`, then ended after 15 s).

### 26.1 The code's layout (refactor, 2026-12-01)

The owner, 2026-12-01, on the review of the code's structure: online only, nothing kept
for co-op; the server's and the client's code apart, role plugins in place of one global
switch, `coop.rs` and `net.rs` split, one table for what the server takes from a player,
fuzz tests of the decoders, smoke scenarios with a server and netbots, the test aids
behind a build feature. Done in stages, each its own commit:

- **Stage 0, co-op's last pieces** (protocol 165): a player's game is always a server's
  (only `--server` hosts since 2026-11-29), so what served a host that plays went: the
  leash and a script's summon of the guests (`Effect::Summon`, `CoopEffect::PlayerMoved`,
  the story wait), the trip beside the host on joining (`coop/rejoin.rs`), the host's
  level and XP (message kind 26), the host's own conversation lines, a guest's hours
  passed with the host's clock (the server's clock passes none), the co-op notes on a
  player's screen (joined, left, lost; the server logs them) and the measuring aid
  `NVF_COOP_CLOCK_FRAME_START`. `host_is_server` and `characters::server_client` became
  one `Coop::server_heard` (a player's game that heard the server's first state);
  `save::KeepSolo`/`SoloBase` are named for what they now do, `JoinAsked`/`JoinedServer`.
  The module notes of `coop.rs` describe the server and its players.
- **Stage 1, the roles** (no protocol change): nvforever's `coop` is `online`
  (`online.rs`, `OnlinePlugin`). The run's role (`online::Role`, server or player) is
  set once before the app is built, in place of the `SERVER` flag; the systems only the
  server runs are added by `online::server::add`, those only a player's game runs by
  `online::client::add`, in ordered sets (`OnlineSet`: inbound, the server's world,
  replication, following the server's world, progress) that keep the frame's old order.
  The server's modules are in `online/server/` (admin, snapshot, gate, areas, far combat,
  authority, holdings, ownership, and `world.rs`: who hears whom, the NPCs sent, the
  server's setup), the player's in `online/client/` (syncing, revive, and `world.rs`:
  following the server's NPCs, the joining hold, the services offered, the NPCs' health
  bars); the game's payloads (look, hit, hurt) in `online/wire.rs`. The chat, barter and
  crafting, accounts, character creation, shared containers, deaths and safe zones are
  each two systems, `*_server` and `*_client`, in place of one that asked which game it
  ran in. `online::server()` stays for the code outside the systems (streaming,
  residents, the window). `online.rs` went from 5146 lines to about 3900; still shared
  and mixed: `take_events` (the link's events), `stand_ins` and `draw`, `progress` and
  `characters::keep_characters`.
- **Stage 2, the link's layers** (no protocol change): `nvf_coop::net` is a folder:
  `transport.rs` (the socket, the encryption of every packet, the bytes counted: knows
  nothing of players or messages), `msg.rs` (the game's messages and events, the types
  the game uses), `codec.rs` (every message into bytes and back: `encode`, `decode`),
  `mod.rs` (`Session`: the peers, the reliable streams, what goes when; `Link`, its
  thread) and `tests.rs`. `Session` holds a `Transport` in place of the socket, the
  traffic counters and the encrypted links among its own fields. Paths stay
  `nvf_coop::net::...`.
- **Stage 3, one inbound table** (§21.5, FOnline's lesson): `online::server::gate` holds
  every message a player sends to one row of a table (`gate::rule`): whether it needs a
  log-in (stage 0's gate), a rate (a bucket per player and kind: a burst at once, then so
  many a second) and the most bytes of its payload. The server's `take_events` passes
  each event through `Gate::admit` before any system sees it; a dropped one is logged at
  most once a second a player, with its kind and why (`gate: player 3: 40 message(s)
  dropped (door: too often)`). The rates are several times what a game sends in play
  [design]: a player's state 60 a second (20 sent), hits 30 (burst 60), doors 10, chat
  4, account messages 4, progress 200 (burst 400: a character in parts); presence (joined,
  lost, left) is not limited. Sizes are the protocol's own limits (`HIT_MAX`, `LOOK_MAX`,
  the reliable stream's `ITEM_MAX`, `TABLE_MAX`; progress by `Progress::wire_len`, at most
  4096). The systems' own checks stay (the chat's one line a half second, the accounts'
  pause after five failed log-ins, `authority`'s checks of hits and moves).
- **Stage 4, fuzzing and tests**: `nvf_coop::net::fuzz` holds the decoders' entry points,
  each of which must never panic whatever the bytes: `packet` (a packet into `decode`;
  what decodes must encode to a packet that decodes again), `item` (every reader of the
  replication stream: chat, trade, changes, digest, carry, loose, stash, life, account,
  notice, effects) and `parts` (forged parts into `parts::Reassembly`, never more than
  `MAX_WHOLE`). They run in every `cargo test` as property tests (a fixed xorshift
  source: random bytes, the magic and version followed by random bytes, and one of every
  message mutated: bits flipped, cut, grown, overwritten; about 200 000 cases, well
  under a second) and under libFuzzer: `engine/nvf-coop/fuzz` (`cargo +nightly fuzz run
  packet`, `item` or `parts`; its own workspace and lock, not built by the checks). The
  game's own payloads (a look, a hit, a hurt: `online::wire`) have the same test. New unit
  tests: the chat's line and its hearers (`online::chat`), a player's area, the space
  tags and the other worldspaces (`online::server::areas`), the test sheet over the menus'
  (`online::creation`), and the inbound gate's rate and size (stage 3).
- **Stage 5, smoke scenarios with a server and netbots** (`tools/smoke/scenarios.toml`,
  area `online`): `online-server-start` (the server alone: it hosts, has no player of its
  own, takes commands and writes its status line; it replaces `online-server-ghost`, whose
  ghost went in phase G), `online-netbots-join` (the server starts three netbots: each
  joins, its area is simulated, `players` lists it) and `online-gate` (two netbots say chat
  lines logged in to no account and flood movement steps: the gate drops both, saying
  why). Each run has a home of its own (`NVFOREVER_HOME=online-home` in its output folder),
  so the server's database is not the shared smoke home's. Two test aids make it one
  process: `NVF_SERVER_TEST_COMMANDS="<seconds>:<command>;..."` (`online::admin`:
  commands as if typed) and the netbots' `NVF_NETBOT_CHAT=<seconds>` and
  `NVF_NETBOT_FLOOD=<steps a round>`, passed on to the bots by the server's `bots`. Not yet:
  scenarios for a logged-in player (picking up, barter, death), which need a netbot that
  registers and makes a character.
- **Stage 6, the online test aids behind a build feature**: `online-test-aids` (nvf-play
  and nvforever, on by default, so the smoke runs and the checks work as before) is the
  one way the online game reads its test aids, `nvf_play::online_aid(name)`: in a build
  without it each reads as unset. Behind it: `NVF_SERVER_TEST_UNSEEN`,
  `NVF_SERVER_TEST_COMMANDS`, `NVF_SERVER_CALM_FRAMES`, `NVF_SERVER_KEEP_PLAYER_SYSTEMS`,
  `NVF_SERVER_HZ`, `NVF_COOP_TEST_FORGE`, `NVF_COOP_TEST_SHEET`, `NVF_COOP_KILL_IN_TALK`,
  `NVF_PLAY_TEST_REMOTE_TALK`, `NVF_PLAY_TEST_CHAT`, `NVF_PLAY_TEST_LOBBY`,
  `NVF_PLAY_TEST_SOCIAL`, `NVF_PLAY_TEST_DRINK_COOP`, `NVF_PLAY_TEST_ARMWRESTLE_COOP`. A
  build for players and servers may leave them out (`cargo build --release
  --no-default-features --features intro-video` in `engine/nvforever`). Not behind it, on
  purpose: what the command line sets through the environment (`NVF_COOP_FRIENDLY_FIRE`
  from `--pvp`, `NVF_COOP_UNLOCK` from `--unlock`), the account's password
  (`NVF_ACCOUNT_PASSWORD`, `--account`'s), the token (`NVF_COOP_TOKEN`), the leaving
  run's notes (`NVF_COOP_ENDED`, `NVF_COOP_NO_LOBBY`), the logs' own switches
  (`NVF_REPLICATION_HUD`, `NVF_REPLICATION_PERF`, `NVF_COOP_NPC_TRACE`), the engine's own
  `NVF_PLAY_TEST_*` (the smoke runs' aids for the whole game, not the online part's) and
  the window's `NVF_SERVER_WINDOW_TEST` (the root workspace's `nvf-server`).
- **Checked at the end** (2026-12-01, one `--release` build): the engine tests of
  nvf-coop, nvf-play and nvforever (56, 2607 and 2267 passed) and fnv-game's; the three
  `online-*` smoke scenarios pass; a live run of a server (`--tick-hz` 30, 33.6 ms
  frames), a headless client that registered an account, logged in and synced, and four
  netbots: all joined, `players` and `cells` listed each with its area run. A headless
  client stops at the character creator's first menu (the menus wait for a person; the
  test sheet skips only the S.P.E.C.I.A.L. window), as before the refactor.

### 26.2 Nothing before the log-in, and a guard against floods (2026-12-02)

From the architecture review: a player's game could play and chat on the server without
logging in to an account, and the server had nothing against a flood of forged
connections. What stage 3's gate (§26.1) already covered: a player not logged in had its
actions dropped (chat, items, containers, barter, death, hits, doors, unlocks, table
games, progress). What it left open, and what was done (protocol 166):

- **Movement only after the log-in.** The gate took a player's state and steps before
  its log-in, so a game that never logged in had a stand-in in the server's world, NPCs
  fighting it and its area loaded and simulated (a forged client could make the server
  load cells round any point). Now the state and the steps need a log-in too
  (`gate::rule`); only presence, the name, the look and the account's messages come
  first. A player's game holds every control and shows the log-in form over a black
  backdrop until it is logged in and its character is ready (`nvf_play::joining`, built
  before), so an honest player loses nothing. The server's reliable stream to a player
  started only once some player was placed (with a state), and a player's game sends its
  log-in only once it has heard that stream: so a player whose stream starts anew is now
  told the rules at once (`replication::tell_rules`), and the account's messages are
  taken whether anyone is placed or not (found by the smoke runs: the bots' log-ins
  waited for ever).
- **Movement and being seen only with a character** (the owner's playtest of 2026-12-02:
  a player still making its character stood in the world for the others). A logged-in
  player's state and steps are taken only once the server keeps a character for it
  (made through the menus and its sheet taken, or read back: `gate::Class::Movement`,
  `characters::kept`; dropped before as `no character yet`), and the link lets it in only
  then (`gate::Gate::let_in`, logged `gate: player N has its character: the others see it
  now`). The netbots make a character too: logged in, each asks for its kept one and,
  with none, sends a sheet (6, 6, 6, 6, 6, 5, 5; Medicine, Guns, Speech).
- **The link lets a player in only when the server says** (`nvf_coop::net::Session::
  set_log_in_gate`, `admit`). The link itself passed some messages from one player to
  the others before the game's gate saw them: its state, look and animations to those
  near it, and a door, an unlock, a table game, a revive and progress to everyone. Until
  the server admits a player (when it keeps its character), nobody hears its state,
  look or animations, it hears nobody's, it is on nobody's list of names, and what it
  would pass on is dropped at the link; a new player in a slot an admitted one had is not
  admitted.
- **A time to log in**: a player logged in to no account (and with no log-in under way)
  `--login-seconds` after it joined (`login-seconds` in server.toml, 180 by default, 0: no
  limit) is sent away (`accounts: player N was logged in to no account 180 s after it
  joined: sent away`), so an idle or forged connection does not keep a player's place.
- **One address's players**: at most `--players-per-address` (`players-per-address`, 4
  by default) players from one address; more are told the server is full. The server's
  own PC (loopback) is not limited (its owner tests there, and the bots run there).
- **Handshakes with a cookie** (`nvf_coop::secure`): a first message of the handshake
  without a cookie is answered with one (`COOKIE`, 23 bytes, shorter than the 39 of the
  first message, so the server never sends a forged address more than it was sent),
  made from the sender's address, its ephemeral key and the time (a keyed hash, its keys
  random each run, good for 30 to 60 s) and kept nowhere; the joining game sends its
  first message again with it, and only then does the server compute the keys and keep a
  link. Before, every first message from any address cost two X25519 operations and a
  link kept for good: forged addresses could fill the server's memory and use its
  processor, and its answer (about 100 bytes) was 2.5 times what it was sent, a way to
  aim traffic at someone else.
- **Limits** on the handshakes kept (`secure::Guard`): one address 8 at once then 1 a
  second (loopback not limited unless the test aid says so), everyone's 200 at once then
  100 a second, at most 1256 links; the resets a server answers packets it cannot open
  with, 100 at once then 50 a second; a link no player is heard on is forgotten 15 s
  after its handshake (before, the server never forgot a link).
- **The log**: what the guard refused, at most once a second while it goes on: `guard:
  N first messages answered with a cookie, N handshakes refused: too many from one
  address, ... joins refused: too many players from one address, N links forgotten with
  no player on them; N links kept` (cookies alone only from ten a second, each join is
  answered with one).
- **The netbots log in** as a player does (§26.1's "not yet"): each registers its
  account `NetBot<n>` and logs in to it when it exists, with the password the server's
  `bots` passes (`netbot-password.txt` in the server's home, made at random the first
  time). Test aids: `NVF_NETBOT_NO_ACCOUNT=<k>` (the first `k` bots log in to none),
  `NVF_NETBOT_SHAKES=<n>` (`n` sockets start a handshake every round from the third
  second), and the server's `NVF_SERVER_TEST_GUARD_LOOPBACK` (this PC limited as any
  address, behind `online-test-aids`).
- **Smoke**: `online-netbots-join` expects a bot's log-in; `online-gate` has one bot
  with no account (its chat and its state dropped) and one logged in (its line passed
  on, its flood of steps cut to the rate); `online-flood` (new): four bots from this PC
  with two players an address and 8 s to log in, five sockets flooding handshakes: two
  joins refused, cookies answered, handshakes refused for the address, the bot with no
  account sent away.
- Not done [design]: a limit on the first messages a second before the cookie (each
  costs one hash and a 23-byte answer: cheaper than what the flood itself sends), a ban
  list of addresses, and a proof of work.

### 26.3 Five faults of the owner's playtest (2026-12-02)

- **Two weapons from one dead NPC.** A player's game ran the solo death drop too
  (`combat::death_drops`): its own copy of the weapon (0xFF80....) lay beside the server's
  (0xFF00....), seen by that player only [observed: home-Pavel's log of 2026-12-02]. On a
  server's client the weapon now only leaves the hand and the body's things; what lies on
  the ground is the server's. Others' weapons no longer wear or break there either (a
  broken one fell the same way).
- **The others' dialogue subtitles.** A player's choices in a conversation are no longer
  sent or shown (`coop_subtitles`, table action 12), and the server's line whose listener
  is another player has no subtitle here (its voice is still heard nearby). A line said
  with a subject set is said to the subject's actor, not `0x14`, so the others know whose
  it is. Lines to nobody or between NPCs show as before.
- **The level-up that came again and again.** Four causes:
  - On a server with no player of its own a condition on `0x14` names nobody
    (`Game::as_subject`), so every perk with a requirement was refused and every perk
    effect with a condition (Educated, Swift Learner) left out: a menu answered with such
    a perk, or any level-up of a character with such an effect, could never be taken
    [observed: "perk 0x0010F09E cannot be taken at level 2", Retention].
    `CoopPlayer::as_player` now makes the character the player for the call, and puts the
    server's own level back after.
  - Experience the server does not give (places found, locks, terminals, the master's
    own scripts in this game) counted in the player's game only, so it reached a level the
    server refused. It no longer counts there, and the server tells its total
    (`CharDelta::xp`) 2 s after a change. **Not yet**: the server giving experience for
    those itself.
  - A character sent while the menu was open was answered with the level before; it waits
    for the menu.
  - Level-up tweaks (perks a level, skill points, level cap...) of one game only: online
    they are off on both sides (`Tweaks::for_online`); the XP multiplier is the server's.
- **NPCs' blows not seen.** A player's game played an NPC's attack only with a weapon
  drawn (`npc_flag::DRAWN`, a held weapon's), so creatures and bare fists never swung; a
  blow without a weapon no longer needs it. A blow that lands (an NPC's on the server, a
  player's in its own game) goes to the others (`coop_social` `Msg::Blows`): its impact
  (blood, sound) on the one struck. Staggers stay the server's (not sent).
- **Grenades, rockets and thrown weapons not seen.** Only shots found at once were sent,
  as they ended. One that flies on its own is now sent as it leaves (`Msg::Flights`: from
  where, at what velocity) and flown in the other games for show: harmless, no reference,
  nothing left on the ground; its game's explosion takes it away.
- **Checked** (2026-12-02, `--release`): the engine tests of nvf-coop, nvf-play and
  nvforever (2607 and 2267 in the last two) and fnv-game's 569 pass; a server with two
  headless clients: a frag grenade and a Super Mutant's missile flew on the other's game,
  a scorpion's and a Fiend's blows were played and showed their impact, each Fiend's
  Switchblade lay once, and a level-up with Retention was taken by the server. The
  subtitles are checked by tests only. A player's puppet drops nothing either.

### 26.4 Arriving in a place (2026-12-02)

The owner: entering a building showed its old state and played old sounds for a moment.
A player's game sent no state while its loading screen was up, so the server answered the
arrival's ask (`Effect::Sync`) about the place the player had left, and learned the new
one only when the screen was down [observed: home-Pavel's log of 2026-12-02, the general
store: answered 12:02:28.332, the interior known to the server .969, the screen down
.905, Chet put 520 units on at .246 of the next second]. Now (protocol 167) [design]:

- **The state goes at once** once the trip is made (`syncing::arrive`, `Arrival::at`,
  `online::send`), behind the screen. A jump over 4000 units in one worldspace (a fast
  travel) is a trip too.
- **The ask names the place and feet.** The server answers when it holds the player there
  and, for an interior, has it loaded with everyone present in it in the actor stream
  (`areas`, `Residents::present_in`), or after 3.5 s; then it sends the area, its NPCs
  there (`Effect::Here`) and the answer. The client waits for those NPCs too (1.2 s at
  most), 5 s in all.
- **An earlier visit's state.** The client's digest goes before the ask, and an interior's
  changed references go whole, those put back as authored too.
- **NPCs.** The tracks of the place left are dropped; a place answered about counts as
  settled (`place_like_host` needed the host's own place, which a server has not), and an
  interior's own actors the server did not list are hidden behind the screen. Outdoors the
  6 s rule stays.
- **Sounds.** The server's script sounds go to every player: a one-shot of another space,
  or asked while the screen is up, is not played (loops are kept: they sound at their
  reference). Items taken or dropped behind the screen make no sound.
- **Checked** (--release; a server and one headless client): six trips between
  Goodsprings, the general store and the saloon: the server answered 0.13-0.49 s after the
  ask, every listed NPC was heard, every put-on happened behind the screen, which was up
  0.70-1.15 s (0.99 and 1.32 s in the owner's log). The sounds are not checked live (no
  ear on a headless client), nor with a second player or many bots.

### 26.5 The health bar's look (2026-12-03)

The owner asked for a better-looking bar and gave a picture (2026-12-02). In
`nvf_play::world_marks`, client only, no protocol change [design]:

- **An NPC's bar** has its level and name over it ("Lvl.20 Super Mutant"), its name from
  the data files, and is the hostile crosshair's red (`reticle::crime_colour`). The level
  is this game's own (`Game::actor_level`): one that follows the player's level is
  reckoned from this player's.
- **The bar** is 132 x 9 interface units in a dark and a light ring, with a lit and a
  shaded strip on the fill; the words have dark edges. The other players' bars have the
  same frame in the HUD's colour, their names as before.
- When it shows is as before: over an NPC this player struck in the last 20 s, not through
  walls. Only the marks that changed are made again, no longer all of them.

### 26.6 Gains the server keeps, ways between places, plugins (2026-12-03)

The owner approved three fixes of the server's authority (protocol 168) [design]:

- **Theft and gambling kept, and counted by the server.** A player's items are the
  server's (§25 stage 1), and what its game alone knew of was taken back at the next sync:
  a pocket picked, a win at a table, a thing bought of another player.
  - *Pockets* (`stash`, `Stash::Steal`): the server rolls, with the player's character and
    the game's chance; the menu moves nothing until the answer. It must sneak, stand in
    reach, and the actor may be pickpocketed. The pocket lists the server's things but what
    the actor wears. Caught: the actor fights that player and lets that account try no more
    this run. A plain take from a living actor (which asked for no roll) and a look in
    another player's pockets are refused. Quick Loot is off on a server: its moves were
    never told.
  - *Stakes and wins* (`wagers`, nvf-play `wager`): each game tells its moves; a stake
    comes off the stand-in, a win is given only against a stake and within limits. Slots:
    exactly what the server's own roll paid. Blackjack and roulette: at most the best bet's
    pay, and the casino's own limit, kept with the character (`casino_earnings`), bans it.
    Caravan against an NPC: out of the NPC's money in the server's world. Poker, darts,
    pool and fillet against made-up opponents: at most three times the stake (poker: the
    seats' stacks) and 5000 caps an hour an account. Between players (caravan, darts, pool,
    fillet, drinking, duels): only out of what they put up. Trades between players go
    through the same book: goods up for the buyer, caps for the seller.
  - *Not yet*: the cards and the roulette wheel are still rolled by the client, so a forged
    client may win within those limits; a live explosive put in a pocket is still the
    client's; ammunition casings a shot gives (`combat::spent_ammo_item`) are still lost at
    a sync.
- **Changes of place checked** (`authority::judge_place`, `passages`). Another place, or a
  jump of over 4000 units a run does not explain, is taken only through a door the player
  stood by, as a fast travel from outdoors (a map marker, another player), as a move some
  script makes of a player, or where the server sent it (join, respawn, pull back). Any
  other is as if not heard: no area is run there, no state of it is sent, the others do not
  see it, and the player is put back with a notice. A joining player's first place is where
  its character is. Not checked: that a marker is discovered, that a door is unlocked, which
  script ran. Aid `NVF_SERVER_TEST_ANY_MOVE`; the server's own netbots are let be.
- **`Sync` answered only when ready.** No answer after 3.5 s whatever is missing: the server
  waits until it holds the player there with the interior loaded and its actors in the
  stream (slow ones logged every 5 s, forgotten after 40 s); the client waits 30 s.
- **Pockets were not open to a server's player at all** (found in the live check): the
  prompt on an NPC was its name only (`activate`, a guest's few talks came first). Now the
  steal comes before them.
- **Checked** (2026-12-03, --release; a server and a client): a game short of two plugins
  refused, by name; a door out and back taken; `coc` to a casino and a door from another
  place refused and the player back in about 1 s; asks answered in 0.13-1.2 s; a pocket
  picked (8 rounds) and a hand caught, nothing lost at the next checks; slots: 800 chips
  won, 5 lost, 10 won, the server's count the same. fnv-game's 569 tests and the engine's.
  By unit tests only: caravan, poker, darts, pool, fillet, drinking, duels, trades; not
  tried live: blackjack, roulette.
- **Plugins compared at the log-in** (`plugins`). The client sends its load order (names,
  and each header's record count) before its log-in; a log-in or registration is refused
  with what to turn on, off or move. Counts are compared for mods only (the game's masters
  differ by language).

### 26.7 The branches put together (2026-12-03)

`online/hp-bar-pipboy` (26.5) and `online/server-checks-0` (26.6) were merged into
`online/p1-server`, protocol 168. They touch no file in common but this one, so nothing was
decided anew.

- **Checked** (92b8a0219, --release): clippy of nvforever, nvf-play and nvf-coop, the
  engine's tests, the four online smoke scenarios, and a server with three netbots and a
  headless client: registered, made its character, came back to it; refused with a plugin
  missing. The health bar was not looked at again (its code is as on its branch).
- **Found, not fixed**: the syncing screen (z 150) comes up at the welcome, over the log-in
  form (z 125), and the server answers no ask before the log-in, so it stands its whole
  30 s (`GIVE_UP`) each join: three of the owner's logs show it, builds before 26.6 too. A
  player lost and back before its place is freed is still logged in: its plugins are not
  compared again.

### 26.8 A player is never healed as an NPC is (2026-12-03)

A player's character used Stimpaks by itself after being hurt [observed: the owner's server
log of 2026-12-03, `npc stimpak: 0xFF00003A uses Stimpak`]. A player is an NPC_ actor in the
server's world, and the rule by which NPCs use the Stimpaks they carry
(`fnv_game::npc_stimpaks`) left out `0x14` only. Since the server owns a player's items and
health, the Stimpak was really used up.

- **Fix**: `Game::heals_itself` leaves out every player (`Game::is_any_player`). NPCs and
  companions heal as before. The protocol stays 168; only the server has to be updated.
- **Looked for the same elsewhere** (code that takes or uses an actor's items by itself):
  eating packages leave players out (`ai.rs`), and grenades are thrown only by an actor the
  combat AI runs, which no log of the owner's server shows for a player.

### 26.9 Grenades and rockets hurt (2026-12-03)

A player's grenades hurt nobody. The server takes a hit only if the weapon can deal it
(`authority::judge_hit`), and it counted the weapon's own damage alone: a grenade's is 1
(its limit came to 56), the rest is its explosion's. So a close blast was refused. A second
fault: the last grenade of a stack was "not in hand" (its kind is `Grenade Throw`, the check
looked for `Thrown`), so even its weak hits were refused.

- **Fix**: a blast may deal what its explosion does, with any ammunition of the weapon; a
  grenade may have left the hand; a launcher whose rocket still flies need only be carried;
  one blast may strike up to 20 more targets a second.
- **Not yet**: a relayed blast still brings no limb damage, no knockdown and no burning on
  the server, and what it does to placed things that can be destroyed stays in the thrower's
  game.
- **Checked** (e59316347, --release, 26.8 too; a server, a netbot and a headless client, the
  same run on 92b8a02 to compare): the old build used a hurt netbot's Stimpak (health 60 to
  98) and refused grenades ("115 damage, more than 56", "holding 0x1F4"); the new one used
  none, a settler was killed by a grenade (115.3) and the netbot hit for 109.4. The engine's
  tests and fnv-game's 569 pass. fnv-game's integration tests: 1288 pass, one fails, the
  `PLAYER_REF` count of `game.rs` and `coop_actor_tests.rs`, which this branch leaves as they
  were. Not tried live: launchers, mines, a grenade at another player's real client.

### 26.10 A name is asked for once (2026-12-03)

The owner: a name is asked for only when an account is made. It was asked for three times:
in `join.cmd` (`--coop-name`), at registration, and in the new character's name menu.

- **One name**: the account's is the player's and its character's.
- **The server** calls a player by its account's name from the log-in on
  (`Session::name_guest`: the list of names, chat, the server window). It does not take a
  name from a Hello, a look, a sheet or a sent character. Before the log-in the `players`
  command and the window say "(not logged in)".
- **The client** has no `--coop-name` and no name menu (the menus are: look, S.P.E.C.I.A.L.,
  tag skills, traits). It puts its account's name on its own player.
- **Old characters** made under another name go by their account's name at the next log-in.
- **The test build's `join.cmd`** asks for the address only. The home folder no longer has
  the player's name: it is `home-player`, or `home-player2` while the first is in use (two
  games in one folder would share a session token and be one player). A second argument
  still names a folder: `join.cmd localhost Alice` uses `home-Alice`.
- The protocol stays 168 (no message changed), but `--coop-name` is gone: an old `join.cmd`
  does not start the new game.
- **Checked** (54d1d4806, release-quick: the owner asked for a quick build; a server and two
  headless clients): both registered and made characters with no name menu, a test sheet's
  name "Forged" was not taken, each saw the other's account name in the list and the chat;
  characters renamed "Courier" and "OldName" in the database came back under their account
  names, and were kept so. Tests of nvf-coop (60), nvf-play (2610) and nvforever (2276) pass.
  Not looked at: the character menus in a window.

### 26.11 No menu stays open on a server (2026-12-04)

The owner: NPCs all over the map stopped moving and fighting, often just after someone went
into a building. The cause was a message box, not the change of place [observed: the
owner's six server logs of 2026-12-03]. Killing Meyers (NCRCF) or Major Knight (Mojave
Outpost) runs a script that shows "... has died!". On the server that box opened as the
game's menu 1001, and nobody sits at the server to press OK, so it stayed open. While a menu
is open the NPCs' combat (`npc_combat::fight`) does nothing, hellos and chats stop, and the
world is not saved ("not now: a script's menu or message box is open"). In each log the
NPCs' combat lines stop within the second the box opened and never come back. Both NPCs
stand inside buildings, which is why it looked tied to going in.

- **Fix** (`online::server::world::server_setup`) [design]: a server answers a box that asks
  nothing with OK as it is shown (`GameConfig::answer_ok_boxes`, as `--no-messages`), so it
  never opens. Any menu a script opens anyway (a box with buttons, the tutorial, a level-up)
  is closed on the next frame as CloseAllMenus closes it: a box gets its first button.
  Each is logged ("online server: menu 1001 ... closed").
- **Not yet**: a box that asks a question on the server is answered with its first button,
  not by a player. Such boxes are best shown to the player whose act caused them
  (`ShowMessageToPlayer`, §8).
- **Checked** (release-quick; a server, two netbots and two Super Mutants spawned beside
  them): `run ShowMessage PrimmMeyersDead` was answered without opening; the same box and
  Major Knight's, opened by force (test aid), were closed 30 ms later; the mutants fought on
  (108 combat lines after the boxes) and the world was saved twice. Clippy of nvforever
  passes; the engine tests were not run.

### 26.12 The second merge (2026-12-04)

`online/stimpak-0` (26.8-26.9), `online/name-once-0` (26.10) and `online/menu-freeze-0`
(26.11) follow one another, so `online/p1-server` moved up to cf3a380 with no merge
commit. The online smoke scenarios looked for a bot's name in its "joined" line, which a
player no longer has before its log-in (26.10): they look for "Player 2 joined" now, the
log-in under the account's name being checked as before.

- **Checked** (--release): clippy of nvforever, nvf-play and nvf-coop; the engine's tests;
  the four online smoke scenarios; a server with two netbots and a headless client that
  made its account and its character under one name; `run ShowMessage PrimmMeyersDead`
  answered without opening, the same box opened by force closed 14 ms later, the world
  saved twice after it.
- **Failing, not new**: fnv-game's `player_ref_guard` (game.rs 37 uses of 36 allowed,
  `listening_player`; coop_actor_tests.rs 7 of 4), since b59283c (26.3). The list is never
  raised; the uses are to be taken out.
- **Still open from 26.7**: the syncing screen over the log-in form for 30 s.

### 26.13 Health and level-ups the server counts (2026-12-04)

The owner: a Stimpak's heal and damage are often not counted, and a level-up repeats
itself. The logs of 2026-12-03 show two causes.

- **Health** [observed: home-server log 215816]: a player's stand-in took the NPC formula
  for its maximum health (`Game::max_health`: 120 for a fresh character), the player's
  game the player's (215). The server compared the two as percentages and sent its own
  health back every ~10 s ("38 %, the server's is 68 % (82)"), so a heal or a hurt was
  undone and a Stimpak healed the stand-in only up to 120. Now the stand-in carries its
  character's level (`put_on_stand_in` sets it, SetLevel's way; the copy read back drops
  it) and `max_health` takes the player's formula for anyone `is_any_player` names, so
  both sides reckon the same maximum. Test: `a_players_stand_in_has_the_players_maximum_health`.
- **Level-ups** [observed: home-player log 202948]: the game raises the level when the
  level-up is taken, before its menu opens; the client's minute's character went out at
  the new level, the server answered with its own at the old one, and the game, its XP
  still enough, levelled up again, the server then refusing "level 2 after level 2". The
  client now holds its character back while its level is above the one the server last
  gave or was asked for (at most 2 min), and for 10 s after asking for a level-up, so the
  server judges the level-up before it compares the character.
- **Skills** [observed: the live check below]: the stand-in's skills came from its
  record, without its character's tags and spent points, so a Stimpak healed 38 on the
  server and 49 in the game (Medicine tagged). `put_on_stand_in` now works out the
  character's base skills with it as the game's own player and puts them beside the
  stand-in (`ActorExtra::player_skills`, never saved; the copy read back drops them),
  which `base_skill` takes first.
- A new character (made, not kept) also starts the client's known level (`Kept::made`).
- `player_ref_counts.txt` lowered: combat.rs 17, pickpocket.rs 14 (the latter already so).
- **Checked** (--release, server + headless client, a fresh account; the old build
  c7234e2 beside it): 60 damage on the server, then a Stimpak in the game. Old: the server
  sent its health eleven times in 3 min (30 % against 52 %), the character "parts from
  the server's (level Some(2) against None)" after `advance`. New: one "health shows"
  line (the server's own damage, then the same), 165 to 214 of 225 in the game and 160
  to 209 of 220 on the server (95 % both, the game a level ahead); no character sent
  while the level-up was not the server's, no "parts" line.

### 26.14 The server's plugins, checked and fetched (2026-12-04)

The owner's decisions (2026-12-04): a game whose plugins are not the server's does not play
there, strictly; the server's own plugins are fetched from the server, not from the test
build's zip. Protocol 169 [design].

- **Before** [observed: the code at c7234e2]: a server took its plugins from `--plugins`
  (server.toml `plugins`), opened each from the home's `mods` folder, else the game's Data
  (`world::open_plugins`, `fnv_install::plugins::plugin_path_in`); a player's game the same
  way, or from the home's `plugins.txt` on a player's start (`setup::plugin_list`). 26.6's
  check sent the client's names and record counts and refused the log-in in words; the
  masters' counts were not compared, and nothing was fetched. `net::VERSION` was the only
  other check.
- **A plugin is its bytes** (`online::plugins`): name, size and SHA-256 (`fnv_util::sha256`,
  no new crate; `serde` added to nvforever, already nvf-play's), hashed once on a thread
  (`start_hashing`: at the start of a server and of a run with `--join`).
- **The server** sends its manifest (every plugin in load order and the largest it hands
  out) to each player as its stream starts (`Account::ManifestPart`, zlib parts; again on a
  new stream), and hands a plugin out in windows of 256 KB (`FileAsk`, `FileChunk` of 1 KB)
  only before the log-in, only a plugin it hands out, read from the file it loaded. **The
  game's masters (FalloutNV.esm and the nine add-ons) are never handed out**: they are
  compared by name and hash only. `--plugin-share-mb` (server.toml `plugin-share-mb`, 256 by
  default, 0: none) is the largest plugin handed out. A player asking for more than twice
  what there is to fetch is sent away; each ask starts its log-in time again.
- **The client** plans on a thread (`plugins::plan`): the same plugins, same order, same
  bytes: it logs in. A master missing or other bytes (another version or language of the
  game), or a plugin the server does not hand out: it does not play there, and the main
  menu's box says which file and why (`Coop::ended_why`, `leave`). Otherwise it fetches what
  it lacks into `<home>/server-plugins/<address>/` (never the game's folder or the
  original's user folder: `fnv_install::guard_write`): only an `.esp`/`.esm` with a plain
  name (`plugins::valid_name`: no folder, no `..`, no device name), at most 1 GB whatever
  the server says, to `<name>.part`, its SHA-256 checked, then renamed; the syncing screen
  says how far (`nvf_play::coop_downed::SyncingDetail`) and holds meanwhile. Then it starts
  again with exactly the server's list: `--plugins` the server's, `--plugin-dir` that folder
  (opened before the mods folder and Data, for plugins only), joined to the same server,
  through a load's handoff with a window (`handoff::join_with`), at once headless. Its own
  other plugins are not loaded there. A run started so whose list still differs does not
  start again. The password of `--account` goes to the new run in its environment.
- **The server does not trust it**: the client sends its own list with the hashes before its
  log-in; if it is not the server's (`plugins::differs`, masters by hash now too), the
  server answers why and sends the game away 3 s later (`accounts::KICK_AFTER`).
- **Plugin reload in a running game** stays out (§15): the restart is the way.
- Tests: manifests compared (`plugins`: same, restart, fetch, refusals, names, folder,
  arguments, hashing in pieces), a fetch checked and a damaged one never kept, the windows
  asked ahead, the manifest in parts (`plugin_sync`), the new messages' round trips
  (nvf-coop).
- **Checked** (--release; a server with `OnlineDailySample.esp` from its home's mods, two
  headless clients with the game's masters only) [observed]: the server hashed its 11
  plugins and handed out only the sample. Client A heard the manifest 2 s after its
  welcome, fetched the sample in 0.05 s, its SHA-256 the server's, started again with the
  server's 11 plugins and `--plugin-dir <home>/server-plugins/localhost`, was welcomed
  again 5 s later, found the same bytes and registered as Alice; the server logged "loads
  the server's 11 plugins, the same bytes". Client B, with a `CaravanPack.esm` in its home's
  mods that differs in one byte of an editor ID, was refused 15 ms after the manifest:
  "your CaravanPack.esm is not the server's: another version or language of the game", and
  left for the main menu. Headless, the main menu's run is not started (the handoff needs a
  window), so its box was not seen; the text goes to it as `leave`'s other ending does.
- **Not checked live**: the server's own refusal and sending away (a forged list; unit tests
  only), a fetch of several megabytes, a windowed restart's handoff. A new account's
  syncing screen still waits its 30 s (26.7, no character made in that run).
- **A player now starts twice** when joining with fewer plugins than the server: once with
  its own, once with the server's. The test build's `join.cmd` loads the masters only and
  no longer copies the sample plugin.

### 26.15 The game's masters by fingerprint, language plugins (2026-12-04)

The owner's friend could not join (26.14's hash of each master refuses a copy of the game
in another language). The owner's decision (2026-12-04): masters are compared by what their
records say but for their shown text; another language plays, another patch or an edited
master does not, and is told which record types differ. Protocol 170 [design].

- **A master's fingerprint** (`fnv_esm::fingerprint`, docs/spec-notes/plugin-fingerprint.md):
  the SHA-256 of each record's type, flags, FormID, group and every subrecord that is not
  shown text (names, descriptions, dialogue lines, string settings, terminal and message
  text, quest log entries); by record type too. FalloutNV.esm takes 0.23 s [observed], on
  the thread that hashes the plugins (`plugins::start_hashing`). `plugins::Entry` carries
  it (`fingerprint`, `types`), and the masters are compared by it on both sides
  (`plugins::same`); a refusal names the types that differ ("your FalloutNV.esm is not the
  server's: another version of the game, or an edited one (its WEAP records differ)").
  Masters are still never handed out.
- **Language plugins** (`<master>_lang.esp`, a localized install's text, fonts.md §2.1): one
  whose every record is its master's, the same but for its text (`fingerprint::text_only`)
  is the player's own. A server loads none (main: "language plugins left out"); a player
  loads its own after the server's list, where it moves no plugin's number (`restart`
  puts them there); the server's check takes them off the end of a player's list
  (`plugins::without_own_text`). One that changes more is left out when the game starts
  for the server (logged with the types it changes).
- **`fnvtool masters fingerprint --data <Data> [--fields]`**: a text report of each master's
  file hash, fingerprint and per-type fingerprints (with `--fields`, per field, text marked),
  and for each language plugin whether it changes only text. Counts and hashes only, none
  of the game's data: a friend's report compared with the owner's says which types (and
  fields) differ. The owner's install: 10 masters, FalloutNV.esm 465 016 records and
  132 282 text fields left out; its `FalloutNV_lang.esp` has no records [observed].
- **Checked** (release-quick, a server with the masters and `FalloutNV_lang.esp` listed,
  two headless clients) [observed]: the server said "language plugins left out
  (FalloutNV_lang.esp)" and sent its 10 plugins. A client whose `CaravanPack.esm` (in its
  home's mods) differs in one letter of an armour's name, `FalloutNV_lang.esp` at the end
  of its list, found "the same bytes" 17 ms after the manifest and registered. A client
  whose `CaravanPack.esm` differs in one byte of an armour's `DATA` was refused: "your
  CaravanPack.esm is not the server's: another version of the game, or an edited one (its
  ARMO records differ)", the main menu's text set. `fnvtool masters fingerprint` gave the
  first copy the original's fingerprint and the second another, its ARMO line differing.
  The hashing thread's lines are now printed to the console (they came before the log).
- **Not measured**: whether a copy of the game in another language differs from the owner's
  in a field this does not count as text (only the owner's install is on this machine).
  If it does, the friend's report says which fields, and the refusal says which types;
  the check is not loosened without that.

### 26.16 One start instead of two (2026-12-04)

26.14 started a player's game twice when it joined with other plugins than the server's
(its own list, then the server's). The owner's decision (2026-12-04): the game remembers
the last server's list and starts with it; it starts again only when the server's list
changed [design].

- When a game's plan finds the server's plugins, the same bytes (`plugins::plan` → `Same`),
  it writes the list it loads into the server's folder of its home,
  `<home>/server-plugins/<address>/load-order.txt` (`plugins::remember`, through
  `fnv_install::guard_write`, written to `.part` and renamed).
- A run with `--join <address>` whose folder has that file (every name a plugin's,
  `plugins::remembered`) starts with that list and that folder as `--plugin-dir`, over
  `--plugins` (join.cmd's masters) and over the home's own list; `--plugin-dir` given (a
  run started again by its server's plan) or Mod Organizer 2 keeps its own (main).
- Such a run is not one "started again" (`plugins::restarted`): if the server's list
  changed since, its plan fetches and starts again as 26.14's does.
- Tests: the list written, read back, and a name with a folder refused.

### 26.17 Mod packages and the server's files over HTTP (2026-12-04)

The owner's decision (2026-12-04, the design artifact's "server mod package and file
distribution"): a server's mods come as packages, with their meshes, textures and sounds,
and players get them from the server; the game's folder is never touched [design].

- **A package** (`online::packages`): a folder, or a `.zip` unpacked once into the server's
  home (`mod-cache/<name>-<hash>/`, `online::zip`: stored or deflated entries, no ZIP64,
  each path plain), in the server's home `mods` folder, with a `mod.toml`: `format = 1`,
  `name`, `version`, `author`, `depends` (other packages by name), `plugins` (their order;
  default `.esm` then `.esp` by name). Its top's plugins and `.bsa` archives (mounted when
  named after one of its plugins, as the game does), and loose files in `meshes`,
  `textures`, `sound`, `music`, `menus`, `fonts`, `shaders`, go to the players; `content/`,
  `scripts/` and anything else stay on the server. `mod.toml` is read as a small part of
  TOML (texts, numbers, lists of texts), with no new crate. A package naming the game's
  master, one that needs a package not there, two of one name, or a loop of dependencies
  is left out, said on the console.
- **The load order**: server.toml's `plugins` (names with spaces now in double quotes, the
  old line keeps working: `server_config::list`), then each package's plugins not named
  there, packages after those they depend on, alphabetically otherwise
  (`packages::load_order`). The server mounts its packages over Data (`Vfs` layers: the
  home's mods folder, the packages in order).
- **The list** goes as before in the manifest (`plugins::Manifest`), now with the packages'
  other files (`Asset`: path, size, SHA-256) and the HTTP port. The server never lists or
  hands out a file whose SHA-256 is one of the game's masters or archives (hashed when one
  is the same size as a file it would hand out, `plugins::is_game_file`).
- **The bytes** go over HTTP (`online::content_http`): `GET /files/<sha256>` only, for a
  file handed out, with `Range: bytes=<from>-`; on server.toml's `http-port` (`--http-port`,
  default the game's port + 1, TCP; 0: none), at most 32 connections at once. A player whose
  HTTP fetch cannot reach the port at all takes the files over the game's link instead
  (26.14's windows, now any file of the list by its place: plugins, then the other files).
- **A player** keeps every fetched file once, under its hash, in
  `<home>/server-content/files/` (written to `<hash>.part`, resumed from there over HTTP,
  kept only with the list's SHA-256; never the game's folder: `fnv_install::guard_write`),
  and the server's folder `<home>/server-content/servers/<address>/` holds hard links to
  them by their paths (a copy where a link cannot be made), with its list `content.txt`
  and 26.16's `load-order.txt` (moved there from `server-plugins`). The run started again
  for that server opens its plugins and mounts its archives and loose files from there over
  the home's mods folder and Data, for that server only (`--plugin-dir`). Before fetching,
  the syncing screen says how much ("The server's files to get: 12.0 MB in 3 files"), then
  how far. A run whose folder is already what the list asks for (`content.txt` at its
  start) logs in; otherwise it starts again once (`plugins::plan_with`'s `view_current`).
- **The rights**: the test build's README says the server's owner answers for the right to
  hand out the mods it holds.
- Tests: `mod.toml` read, packages ordered (dependencies, a missing one, a loop, two of one
  name), what a package shares, plain paths, the load order; a zipped package unpacked
  once, never outside its folder; `GET` parsed, a file fetched and resumed over HTTP and
  a wrong one thrown away, an unknown hash refused; the plan with files (fetched, counted
  on from the plugins, too big, a path out of the folder), the server's folder built with
  links and nothing else; names in quotes in server.toml.
- Live check [observed 2026-12-04, release-quick, server on 27995, HTTP 27996]: a server
  home with a folder package (`LiveSample.esp`, a v104 `LiveSample.bsa`, a loose texture,
  `content/` and `scripts/`, and a copy of `CaravanPack - Main.bsa` renamed) and a zipped
  one depending on it. The server logged both packages in order, mounted them ("archives
  LiveSample - Main.bsa, LiveSample.bsa"; the zip from `mod-cache`), left the game's
  archive out of the list ("a file of the game's own: never handed out") and sent 4 files
  over HTTP, not `content/` or `scripts/`. A game with the masters only fetched the 4 over
  HTTP (SHA-256 checked), started again once with the server's folder mounted ("archives
  LiveSample.bsa; 2 loose files") and logged in; started again by hand without `--plugins`,
  it opened the remembered list and folder at once and logged in with no second start. A
  game with a text-changed `CaravanPack.esm` and `FalloutNV_lang.esp` did the same (the
  language plugin kept as its own); one with an ARMO field changed was refused ("its ARMO
  records differ"). Every run passed `--data` and `NVF_REPORTS=0`. A setup line now says
  what each package or server folder mounted over Data.

### 26.18 The online launcher: the test build from the server (2026-12-04)

The owner's ask (2026-12-04): a very simple launcher to update the test build, which friends
unpacked from a zip by hand, though the server and every player must run the same build (the
protocol changes). The owner chose to fetch it from the game server, and asked that the
server's address and the game's folder be remembered [design].

- **The server** (`online::content_http`): when its own folder (the folder of the running
  `nvforever.exe`) holds `build-id.txt`, it lists that folder's files on its HTTP port
  (26.17's, the game's port + 1 by default) at `GET /build/manifest`, as text: `nvf-build 1`,
  `id <the first line of build-id.txt>`, then `<sha256> <size> <path>` a line (`/` between
  folders), and hands each out at `GET /files/<sha256>` as it does the packages' files. The
  list is made once, on a thread of its own, when the HTTP port opens; a folder without
  `build-id.txt` (a developer's `target`) is never listed, nor one of more than 20 000 files.
  Never listed: the players' own files (`home-*` folders, `ads_sway.ini`, `server.toml`,
  `nvfo-launcher.ini`) and what is not the build (`.zip`, `.part`, `.lock`, `.log`, `.old`,
  `.tmp`, `.pdb`). With `http-port = 0` there is no list.
- **The launcher** (`crates/nvf-online-launcher`, `nvfo-launcher.exe`, egui as the server
  window): one window with the server's address and the Fallout: New Vegas folder (a picker
  on Windows), both kept in `nvfo-launcher.ini` beside it. **Update and play** fetches the
  list, hashes the files of its own folder, fetches those that differ into `<file>.part`
  (resumed from there, kept only with the list's SHA-256), puts them in place, then starts
  `join.cmd <address>` with `FNV` set to the game's folder, in a console of its own.
  **Update** and **Check** do the first part only; **Play without updating** the second.
  `nvfo-launcher.exe --update <address>` (or `--check`) does the first part without a
  window, its lines in `nvfo-launcher.log`, exit code 0 or 1.
  A folder holding only the launcher becomes the whole build at its first update. Files the
  list no longer names are left; paths outside the folder, with a drive, or naming the
  player's own files are refused. A file in use (the game or the server running from the
  folder) is said, and Update goes on where it stopped. A newer launcher in the list replaces
  the running one (renamed `.exe.old`, removed at the next start) and starts again.
- **The address** is `host` or `host:port` (the game's port); the HTTP port is that + 1, as
  26.17's default. A server with another `http-port` is not reached by the launcher [design:
  kept simple; the owner's server uses the default].
- **The test build** gains `nvfo-launcher.exe` and `build-id.txt` (the commit's short hash);
  the zip holds both. A friend needs only the launcher in an empty folder.
- Tests: the launcher's addresses, paths kept inside and off the player's own, the list
  read; the server's list made without the player's own files.
- Live check [observed 2026-12-04, build 8974b1c, release-quick]: a server started from the
  test build's folder (its server.toml, `--host 27990`, a home of its own, `NVF_REPORTS=0`)
  said "build: the test build 8974b1c (47 files, 280.5 MB) goes out over HTTP"; its
  server.toml, ads_sway.ini and home-* folders were not listed. `nvfo-launcher.exe --update
  localhost:27990` in an empty folder holding only itself and `home-live\keep.txt` fetched
  46 of 47 files in 6 s, exit 0, every file's SHA-256 the same as the build's, keep.txt
  untouched, no server.toml, ads_sway.ini or home-* came; a second run said "0 of 47 files
  differ"; with one file deleted, the next run fetched just it. The window opened
  ("NVForever Online") and closed.
### 26.19 No plugins line to write (2026-12-04)

The owner (2026-12-04): a server whose `plugins` line listed `NewVegasAdditions.esm` before
`DeadMoney.esm`, its master, ran without it [observed: the owner's server log, "requires
master DeadMoney.esm, which loads after it"]; "we wanted the plugins not to be written in
the ini".

- **Without a `plugins` line** (no `--plugins`), a server builds its list: the game's
  masters in Data (FalloutNV.esm, then the add-ons present, in their fixed order), then the
  plugins lying in its home's mods folder itself (`packages::loose_plugins`: `.esm` first,
  then by name; language and official names left out), then the packages' (26.17).
- **Each plugin after its masters**: a server's opened list is sorted by the masters each
  names in its header (`fnv_esm::loadorder::after_masters`, a stable topological sort: the
  list's order otherwise), with a warning for each plugin moved ("moved after its master
  DeadMoney.esm"). A list given in server.toml is sorted the same way instead of losing the
  plugin. A plugin whose master is in neither list nor folder is still left out
  (`drop_unloadable`, "requires master …, which is not in the load order"), a line in the
  log and so in the server window's console.
- **What it loads**: a `server: load order (n): …` line at the start, and the console
  command `plugins` (the order, then each plugin moved or left out).
- The template server.toml has the line commented out, with the above; an owner's own line
  still works. Players are unchanged: they load the list the server sends.
- **Fixed: a mod in Data was taken for the game's own file.** 26.17's guard hashed every
  `.esm` and `.bsa` in Data of a size it hands out, so `NewVegasAdditions.esm` in the
  server's mods folder, the same bytes as Data's `New Vegas Additions.esm`, was never handed
  out and a player without it got "the server answered 404" [observed: live check, below].
  The guard now hashes the official masters and archives only (`plugins::
  is_official_archive`: `Fallout - *.bsa`, `Update.bsa`, `<master> - *.bsa` [observed: the
  Steam Data folder]); a file the server still does not hand out is named to the player
  ("the server does not hand out X").
- Tests (written, not run at the owner's request): the order moved after a master listed
  later; an ordered list, a missing master, a second copy and a loop moved nothing; only
  the game's own archives are official.
- Live check [observed 2026-12-04, release-quick]: a server with no plugins line and, in
  its mods folder, `NewVegasAdditions.esm`, `OnlineDailySample.esp`, `Raiderbase.esp` and
  `Orphan.esp` (a copy naming a master `FalloutNX.esm`) loaded the 10 masters, then
  NewVegasAdditions.esm, OnlineDailySample.esp, Raiderbase.esp, left Orphan.esp out with its
  reason, and `plugins` (the test aid's console command) listed the same. A game with the
  masters only fetched the 3 over HTTP, started again once and logged in. A server given
  `--plugins FalloutNV.esm NewVegasAdditions.esm DeadMoney.esm HonestHearts.esm` moved
  NewVegasAdditions.esm after DeadMoney.esm and HonestHearts.esm and then left it out for
  its master OldWorldBlues.esm, which that list did not have.

### 26.20 Drops, pickups, locks and doors checked (2026-12-04)

Built on online/server-checks-1 (from p1-server, where it is §26.13) and merged onto
online/launcher-0 as online/checks-launcher-0 (§26.19 there), then onto online/test-combined as
online/checks-combined (2026-12-05), for the test build.

The owner approved four fixes (2026-12-04): the server took a player's drop, pickup, unlock
and door on its game's word. A forged client could place in the world any item it never
held (the stand-in's count only warned after), take any loose item from anywhere, open any
lock and hack any terminal, and open any door from anywhere; the link itself passed its
unlocks and doors on to the other players before the server saw them. Now the server checks
each first (`online::server::checks`) [design]; an honest player loses nothing:

- **Drops** (`replication::host_loose`). Only what the player's stand-in holds (the server's
  count with its moves not yet on it, `characters::held_by`), at most that much (a drop of
  more places what it holds), and only within 2500 units of where the server has the player
  (a throw and its fall; the client tells a drop once it lies still, up to 10 s). Refused:
  the client's own copy is taken away (`Loose::Refused` with count 0 for its own reference:
  an older client ignores it) and the server's count is told it (`Kept::recount`), so the
  item is back in its inventory.
- **Pickups** (`Loose::Took`). The stand-in within 600 units of the item (the reach of a
  shared container's take, four times the game's activation reach, for the stand-in's lag).
  Refused: `Loose::Refused` (the client gives it back) and the item sent to that player
  again (`Repl::resend`). A world item (not a player's drop) another owns is a theft by the
  game's rules on the player's character (`Kept::crime`, `Game::player_stole`: karma; audit
  `crime`).
- **Unlocks** (online.rs `Event::Unlocked`). The stand-in within 600 units. A lock: its key
  held, or the character's Lockpick (by the game's rules on its character,
  `characters::as_character`) at the lock's level with a bobby pin held (`lockpick::may_pick`;
  the pins a picking breaks are the client's intents as before, none is taken here). A
  terminal: open to the player already (unlocked, hacked, its password held), or the
  character's Science at its difficulty (`hacking::may_hack`). Taken: unlocked in the
  server's world and sent on to every player by the server; an owned lock picked costs karma
  (`Game::player_opened_lock`). Refused: the lock's state is sent to that player again.
- **Doors** (`share_doors`). The stand-in within 600 units, and a door the server holds locked
  is not opened unless the player holds its key (then it is unlocked for good, as the game's
  activation leaves it). Refused: the door's state sent to that player again. A door that
  leads elsewhere is a way (`passages`, §26.6) only when it is unlocked here or its key is
  held (`a locked door is no way`; the refusal says "its door is locked").
- **The link** (`nvf_coop::net`) passes no player's unlock or door on itself any more: the
  server sends on what it takes. No message changed; the protocol stays as it was (168 on p1-server, 170 with the launcher).
- **Containers** (`stash`). One the server holds locked is neither shown nor taken from or
  put in; a take out of one another owns (not a body) is a theft as above.
- **Log and audit**: `checks: player N (name)'s drop refused (k so far): why`, at most once a
  second a player and kind, audited then (`refused-drop`, `refused-pickup`,
  `refused-unlock`, `refused-door`).
- **Test aid** (a client's, behind `online-test-aids`): `NVF_COOP_TEST_FORGE` takes the
  parts `drop:<form>:<n>`, `fardrop:<form>:<n>`, `take:<ref>`, `unlock:<ref>`, `hack:<ref>`,
  `door:<ref>:<0|1>` (hexadecimal): sent as messages, one every 3 s from 8 s after the
  character is ready, whatever the client's world holds.
- **Checked** [observed, 2026-12-04]: clippy (`-D warnings`) of nvforever, nvf-play and
  nvf-coop; a release-quick build; a live run in Goodsprings (a server with FalloutNV.esm
  only, 2 netbots, a headless client registering and forging the acts above). Refused, each
  logged and audited: a drop of Moonshine ("its stand-in holds none"), a drop 5000 units away
  ("more than 2500"), a pickup of Moonshine 0x00108BAC 1627 units away ("more than 600"), the
  Floor Safe 0x0010873F ("Lockpick 17, the lock needs 75"), a terminal in another cell ("not in
  the player's space"), a door 1737 units away, and door 0x00108BC7 while locked ("locked
  here"). Taken: a drop of 5 caps (placed, the client's copy replaced), the Paperweight
  0x00108732 (a theft from GSTrudy's: karma -5, audit `crime`), terminal 0x0010872F ("checked:
  hacked"), door 0x00108BC7 unlocked ("checked: picked", an owned lock: karma -5) then opened,
  door 0x00108BC8 opened. Each unlock comes three times (the link's copies): the server sends
  on only the one that changed its world. The engine's tests were not run (the owner's wish
  that day); the new unit tests (`checks`, `authority`, `passages`, nvf-coop's
  `doors_reach_everyone`) wait for the next test run.
- **Not yet**: the owner of a stolen item or picked lock does not turn on the player (the
  game's detection does not run for a stand-in: only karma and the audit); a refused hack
  leaves the client's own terminal screen hacked until it is opened again; a locked shared
  container and a locked door as a passage were not tried live; the client putting back a
  refused lock or door (the state sent again) was checked by reading only.
- **On the combined branch** [observed, 2026-12-05, build 1c7f561, release-quick]: clippy
  again, then the same live run gave the same refusals and takes, line for line, and the
  test build (`NVForever-online-test-1c7f561.zip`) was made from it. The run's test aid
  `NVF_PLAY_TEST_ACCOUNT` must wait for the log-in screen, which now opens only after the
  plugins are checked (`10:register,...`; at `1:` its fields were filled before the screen
  and lost, on d9d4b80 as well).

### 26.21 A server runs nothing only a screen needs (2026-12-05)

On online/server-lean-1 (from online/checks-combined). The server is the same game run
headless (§26.11 closed its message boxes); the owner asked (2026-12-05) that it stop running
what exists only for someone at a screen, with the game's logic left as it is. Each is gated
by `nvf_play::own_player` (false on an online server) rather than its plugin taken away, so
the resources and messages the plugins register stay and no other system is skipped [design]:

- **Sound**: the output thread opens no device on an online server (`audio_out::watch`,
  logged `audio output: none on an online server`); the mix runs into nothing at the
  real-time rate as it does without a device, so sounds still end when they would. Music,
  the ambient loops and rumble do not run.
- **Faces and bodies for the eye**: lip-sync, head turning, facial expressions (`mfg`,
  `check_heads`, `combat_face`) and foot IK.
- **The screen's effects**: shake, blood splatter on the screen, weather effects, decals and
  the night sky.
- **Menus and conversations never hold the world**: `Game::no_pause` is on for an online
  server (as in a co-op session), the play state is never put in Menu by a script's menu
  (`hold_player`), and the NPCs' fights (`npc_combat::fight`) no longer stop while a menu or a
  conversation is open in the server's game: before, a conversation the server's game held
  stopped every fight on the map until it closed.
- **Checked** [observed, 2026-12-05]: clippy (`-D warnings`) of nvforever and nvf-play; a
  release-quick build; a live run in Goodsprings (`NVF_SERVER_HZ=0`, 2 netbots, 4 super
  mutants spawned beside them, a script box and a forced box, a save, a stop at 120 s), old
  build 1c7f561 against the new, run side by side so the machine's other load (another
  session's builds) fell on both alike. The new server opened no sound device, its boxes
  were closed as before, its NPCs fought (409 and 684 combat lines, 164 and 128 hits on the
  bots, against 531 and 496, 114 and 141). **The frame rate did not change**: 93.9 against
  95.6 frames a second, then 69.6 against 70.0 (within the runs' noise). What the server's
  frames cost is its AI, physics and animation, not the screen-only systems.
- **Not yet**: the particles of effect shaders (`effect_particles::build`, a burning actor's
  flames) and shot effects (`shot_fx`) are still built on the server; the cost of a frame
  wants the span profile (`NVF_PLAY_TEST_PROFILE`, a `--features profile` build) before the
  next step. The engine's tests were not run (the owner's wish).

### 26.22 A player's hits judged by the server's rules (2026-12-05)

The owner approved item 5 of the audit (2026-12-05): a client reckoned its own hits, and
the server took their damage up to six times the weapon's with their range and rate
checked (`authority`, P6); it did not look for walls, only logged the ammunition, and
took the client's criticals and limb damage. A forged client dealt six times the damage,
shot through walls and fired with no rounds. Now, after `authority`'s checks, the server
judges each hit itself (`online::server::hits`) [design]; an honest player's hit lands as
before:

- **Sight.** A ray against the server's own collision in the player's area (walls, rocks,
  the ground; doors, clutter and props left out, as for moves) from the shooter's eyes
  where the server holds its actor (standing or crouching height) to the target's body
  now or where it stood over the last 200 ms. All blocked: refused. A blow the same. A
  blast's hit (location -1) is not checked: where it went off is not in the message.
- **Ammunition.** A gun's hit costs its Ammo Use over its projectiles, paid out of what
  the player's intents said it spent (`characters` takes that off the stand-in and tells
  `hits`). A hit not paid so (it comes before its intents, which wait a second) the
  server spends off the stand-in itself at once, and the player's intents of the same,
  when they come, do not take them again (`Kept::advanced`); so each hit costs a round
  held, told or not. None paid and none held: refused. Rounds spent and not hit (misses) pay later hits, up to two
  magazines. A blast's hit needs the ammunition held or spent; a thrown weapon's or a
  mine's, the item held or thrown in the last 2 minutes.
- **Damage.** By the game's rules on the player's character as the game's player
  (`characters::as_character`, `nvf_play::combat::rules_hit`): the weapon's damage and
  its condition on the stand-in, the character's skill, Strength, Luck, arms and damage
  perks, the ammunition's effects (the most of the kinds held), the body part at the hit's
  location (the target's own, or the most of that location when the server has no posed
  parts for it), a power attack's multiplier when the state shows one and a sneak
  attack's when it shows sneaking. The client's damage before armour, body part
  multiplier, DT ignored, the ammunition's armour changes and limb damage are taken up to
  that ×1.5 + 3 (weapon mods and effects the server does not see); the health damage is
  then the server's own armour step on its actor (`RemoteHit::by_rules`,
  `armoured_damage`), not the client's.
- **Criticals.** Taken while the player's criticals stay within its chance: the expected
  count over about its last hundred hits, three deviations and two over. Beyond, the hit
  lands as no critical. A sneak attack's (the state sneaking) is always taken.
- **Log and audit**: `hits: player N (name)'s hit refused (k so far): why`, `...'s critical
  refused`, `...'s damage refused: ... taken, cut to the rules' damage with their slack
  (30 before armour cut to 25 (the rules give 15); ...)` (the hit lands, cut), at most once a second a player and kind, audited `refused-hit`; `hits: player N hit
  with X beyond what its game told it spent: the server spends n of F off its stand-in`.
  The server's netbots are let be. No message changed; the protocol stays 170.
- **Test aid** (`NVF_COOP_TEST_FORGE`, §26.20): `wield:<form>` (the state shows it in hand
  from then on) and `hit:<ref>:<damage>:<n>[:c]` (`n` hits with it at the torso, criticals
  with `c`).
- **Checked** (2026-12-05, release-quick build of 28b3ff7, a server with two netbots and a
  headless client forging its hits in the Prospector Saloon; clippy -D warnings of
  nvforever and nvf-play; engine tests skipped at the owner's request): from the back
  room's desk every hit on the bar room's NPCs refused, `a wall between the player and
  it`; from the bar, hits on Goodsprings Settler taken and Sunny's (behind a wall)
  refused. A 10mm pistol's 30 and 120 cut, `30 before armour cut to 25 (the rules give
  15)`, the NPC's armour taken here (`24.8 before armour ... DT 3.0 ... 21.8 dealt`).
  Three rounds held and none told spent: `the server spends 1 of 0x00004241 off its
  stand-in` for each of three hits, the fourth `no ammunition: none of its 3 kinds held or
  spent`; a 9mm pistol with none of its ammunition refused the same. Three criticals in a
  row from the first hits were taken (within the two free).
- **Not yet**: a blast's hit is not checked for walls; weapon mods are not seen (hence
  ×1.5); the target's perks on the critical chance are not counted; a power attack and a
  sneak attack are taken from the state's flags; which ammunition is loaded is not known
  (the best held is counted).

### 26.23 The work branches merged into online/p1-server (2026-12-05)

The owner asked for the work branches to be merged. online/p1-server (c7234e2) was an
ancestor of online/hit-checks-0, which already held every later branch: hp-level-0,
esp-sync, launcher-0, test-combined, server-checks-1 (but its last commit),
checks-launcher-0, checks-combined, server-lean-1 and the hits' checks; hp-bar-pipboy
and the older branches were in p1-server before. So online/p1-server was moved forward
to efa925e, and online/server-checks-1's last commit (d5514d9, line ends only; the files
are LF already) joined with the tree kept (82e59e0). Left out: online/server-lean-0, the
wip that online/server-lean-1 replaced. Protocol 170.

- **Checked**: the merged tree's code is that of test build 28b3ff7 (only this document
  differs), which was built with release-quick and live-checked (§26.22) and is the test
  build in the folder; no new build was made. Nothing pushed.

### 26.24 The game's archives checked, the server's mods in Data handed out (2026-12-05)

The owner's ask (2026-12-05): a player's meshes, textures and animations were never checked
(26.14 checks plugins only), so a game with see-through walls or faster animations played;
"and the resources should come from the server too". Protocol 171 [design].

- **The game's own archives by fingerprint** (`fnv_bsa::fingerprint`,
  docs/spec-notes/archive-fingerprint.md): the SHA-256 of each file's decoded bytes by path,
  by top folder, leaving out `sound\voice\`, `menus\`, `fonts\`, `textures\interface\`,
  `music\`, `sound\songs\`, `video\`, `shaders\` (a translation's folders and nothing a cheat
  comes from), so another language plays and an edited archive does not. Every game, server
  and player, fingerprints the game's own archives it mounted (`online::resources`:
  `Fallout - *.bsa`, `Update.bsa`, the add-ons'; not a mod manager's
  `Fallout - Invalidation.bsa`) on the plugins' thread, and keeps them in its home
  (`server-content/archive-prints.json`, by file, size and time): the owner's 25 archives
  take 31 s the first time [observed: fnvtool, below], nothing after.
- **Compared**: the server sends its own in the manifest (`Manifest::archives`); a player's
  plan refuses before anything is fetched when its mounted ones differ: "your Fallout -
  Meshes.bsa is not the server's: another version of the game, or an edited one (its meshes
  differ)", one missing ("… (a part of the game) is needed"), one more ("… is not the
  server's: take it out of the game's Data folder"), another order (the archive list,
  `.override` files). An archive with no file counted (`Fallout - Voices1.bsa`) is the
  player's language and not compared. The game's report before its log-in carries its
  plugins and its archives (`resources::Report` in `PluginsPart`); the server checks both
  and sends a game whose archives differ away as one whose plugins do (26.14).
- **A player's mount is locked** (`fnv_vfs::set_lock`, `resources::lock`): a run with
  `--join` mounts the game's own archives from Data only, the server's folder only as far as
  its `content.txt` names, NVForever's own `coop-assets` only where they add a file; of its
  own loose files (Data, the home's mods folder, Mod Organizer's) only those in the folders
  left out above. Its own mods (other archives, loose meshes, textures, animations, sounds)
  are left out there, one log line says how many ("online: this game's own mods left out on
  a server … archives none; 324 loose files"), and they stay for its other games.
- **The server's folder checked each start**: each file the run mounted from it is hashed
  again before the plan; one changed since its fetch is thrown away with its kept copy and
  fetched again (the run then starts again with it). Not cached: the server's files are a
  mod's size, not the game's.
- **The server hands out what it loads** (`resources::server_files`): besides its packages
  (26.17), the archives it mounts from its Data or home's mods folder that are not the
  game's (a mod's `<plugin> - Main.bsa`), and the loose files there in `meshes`, `textures`,
  `sound` (not `sound\songs`), `menus`, `fonts`, `trees`, `lsdata`, `lodsettings`, `facegen`,
  but a loose file the same as the game's own archive's copy. Music, radio songs, videos
  and the original's shader packages lie loose in the game's own Data [observed: the
  owner's Steam Data] and are never handed out, nor anything else there (the script
  extender's folder). A player fetches them as the packages' (26.17) and mounts them from
  the server's folder, so a server's animation or texture mods in Data reach every player.
- **`fnvtool masters archives --data <Data>`**: a text report of each of the game's
  archives' file hash, fingerprint and per-folder fingerprints, to compare a friend's
  install with the server's (counts and hashes only).
- **What it does not stop**: a game whose program was changed can send any report and
  mount anything (the code is open). These checks keep honest games on the server's files
  and stop a swapped file; what a player does is the server's own check against its own
  data (its line of sight through its own meshes, 26.22). The kept fingerprints trust a
  file's size and time.
- Tests: an archive stored otherwise, or with another language's voices, prints the same,
  a changed mesh does not, one of voices only has no folder (fnv-bsa); archives compared by
  name, order and fingerprint, voices-only ones skipped, an unread one never the same; what
  a server hands out loose; the report read back (nvforever `online::resources`); the
  game's archives known by name (fnvtool).
- Live check [observed 2026-12-05, release-quick, the owner's Steam Data, server on 27985,
  HTTP 27986; headless games, each with a fresh home, `--data` and `NVF_REPORTS=0`]:
  - Server, the 10 masters: "543 files of the mods in Data and the mods folder go to the
    players too (0 loose files the same as the game's own left out)", "523 files go out over
    HTTP" (the same bytes once), "the game's 21 archives fingerprinted (21 read …) in
    29.55 s"; started again with its home: "0 read … in 0.00 s".
  - Player A (registering): "this game's own mods left out on a server …: archives none;
    601 loose files", 21 archives in 15.49 s, 543 files (73.8 MB) fetched over HTTP in 5 s,
    one start again with `--plugin-dir` ("543 loose files" mounted over Data; "0 read" this
    time), then on the server "accounts: player 1 loads the server's 10 plugins, the same
    bytes, and the game's 21 archives, the same fingerprints". The fetched
    `meshes\characters\_1stperson\1hpAim.kf` in its server folder is a hard link to its blob
    in `server-content\files`.
  - One byte of that `.kf` changed (file and blob, one hard link), A started again: "…
    1hpAim.kf is not what the server handed out (changed since): thrown away, fetched
    again", "fetching 1 files …", a start again, logged in; the file's SHA-256 the server's.
  - `NVF_ARCHIVE_ORDER` with `Fallout - Meshes.bsa` first: "the game's archives load in
    another order (Fallout - Textures.bsa must be number 1): check the archive list …";
    without it: "Fallout - Meshes.bsa (a part of the game) is needed: install it" (20
    archives fingerprinted). Both before any fetch, both sent to the main menu.
  - `--data` a folder of hard links to Data's top files with a copied `Update.bsa`, one byte
    changed 200 000 bytes into `walllong.nif` (stored uncompressed): "your Update.bsa is not
    the server's: another version of the game, or an edited one (its meshes differ)". Such a
    folder must not hold the home or the program (the overlap check refuses the run, right).
  - The main menu's words for an archive refusal open "This server's plugins are not this
    game's: …" (the plugins' wording, 26.14), not quite right for an archive.
  - `fnvtool masters archives --data <Data>`: 22 archives (with `Fallout - Invalidation.bsa`,
    no file counted) in 55 s while a build ran. 2 netbots (protocol 171) joined, logged in
    and had their characters taken.

### 26.25 Hardcore, an XP multiplier and admins' godmode (2026-12-05)

The owner asked (2026-12-05) for more server settings: Hardcore mode on or off, an XP
multiplier, and godmode for the admin. There were no admins: accounts had no roles.

- **Admins** (`online::roles`, `online/server/roles.rs`): the accounts named in `admins`
  (server.toml, `--admins`; names split at spaces or commas, any case), and those the
  operator's `admin <player> on|off` makes for this run. `admins` lists them. A player is
  one by its account's name; one logged in to no account is none. The in-game item window
  (§26.26) asks the same `roles::is_admin`.
- **Godmode** (`god <player> [on|off]` at the console or the window's God button, or
  `/god [on|off]` in the chat from an admin itself; the answer is a notice on its screen,
  the line goes to nobody else): only an admin, and taking the admin away ends it. Kept by
  account for the run (a player that comes back is still in it; a server started again
  forgets it). On the server the stand-in is in `fnv_game::Game::coop_gods`, which
  `Game::is_immune` counts: no hit, blast or Health effect lands on it, no damaging effect
  changes its values, so it cannot die there; its game is told
  (`repl::Effect::Standing`, protocol 172) and turns on its own god mode (`tgm`'s,
  `nvf_play::combat::set_god_mode`), so it takes nothing off either; a player whose godmode
  ends has it turned off again. [design] Whatever more the game's own god mode lets that
  game do, the server still counts the ammunition it spends (§26.22) and its items.
- **Hardcore** (`hardcore = on|off`, `--hardcore`, off by default): the server's world
  plays by it (`fnv_sim::World::set_hardcore`: ammunition's weight; the effects whose
  conditions ask for it), and each player is told with the same `Effect::Standing` when its
  stream starts; its game then plays by the server's mode over its own setting and over a
  script's SetHardcore (`nvf_play::hardcore::force`), and lets go when it leaves, its
  setting untouched. The needs (water, food, sleep, rads) are still counted by the
  player's game (client-trust-gaps item 8): a changed client can skip them.
- **XP multiplier** (`xp-multiplier`, `--xp-multiplier`, 0 to 100, 1 by default): the XP
  the server's events give (kills, rewards, script XP: `characters::Kept::earned`) is
  multiplied before the character's perks; a loss is not. The player's game shows its own
  count of a kill at once and takes the server's total two seconds later (§25 stage 3).
- **Window**: the players' tab has Admin and God switches (from `admin` and `god` in the
  status line's players).
- **Checked** [observed 2026-12-05, merged build 07aeb6b (with §26.24 and §26.26, protocol
  174), release-quick, the test build]: clippy (`-D warnings`) of fnv-game, nvf-server,
  nvforever, nvf-play and nvf-coop; the engine's tests not run (the owner's wish). A server
  with a copy of the test server.toml (the 10 masters, `hardcore = on`, `xp-multiplier = 3`,
  `admins = NetBot1, GmTester`), 2 netbots and 2 headless clients (`NVF_COOP_TEST_SHEET`)
  driven by `NVF_SERVER_TEST_COMMANDS`: "server: admins: gmtester, netbot1", "server:
  Hardcore mode on, XP x3", "standing: the server's world plays in Hardcore mode on", each
  player "standing: <name> is told: Hardcore mode on, godmode off"; `god NetBot2 on` before
  it was one: "error: NetBot2 is not an admin (admin NetBot2 on, or admins in
  server.toml)"; NetBot1 in godmode after `DamageAV Health 5000`: "GetAV Health >> 200", no
  death; NetBot2, its godmode off: 200 to 180 after `DamageAV Health 20`; `admin NetBot2
  off` ended its godmode ("NetBot2 is told: Hardcore mode on, godmode off"). `RewardXP 100`
  on GmTester: "xp: +300 XP from a script", its character 10 to 310 XP, the client "holdings:
  the server's XP taken: 310". The clients: "standing: the server plays in Hardcore mode on:
  this game plays by it", "hardcore: Hardcore mode on (the server's)"; after `god GmTester
  on`, "standing: godmode on (the server's word)", and `DamageAV Health 50` took nothing
  off it. Without a sheet a headless client stays in the creation and has no stand-in (a
  first run: godmode for netbots alike, the GM spawns "no body on the server yet").

### 26.26 The game master window: items found and spawned (2026-12-05)

The owner asked for "in the game, for the GM, a window with a search over items, and spawn
them". A game master is an admin (`online/server/roles.rs`, §26.25: the accounts in
`admins` of server.toml, and `admin <player> on|off` for the run).

- **Protocol 173** (172 was §26.25's): a new reliable kind `repl::Gm` (13): `Role { admin }`, server to
  client, and `Spawn { form, count }`, client to server.
- **The server** (`online/gm.rs`, `gm_server`) tells each logged-in player whether it is
  an admin, again whenever that changes. A spawn from a player who is not one is refused
  with a notice and a `gm:` warning. An admin's spawn must name an item of the load order
  (a form with item data: weapons, armor, ammo, aid, books, keys, misc, notes, carried
  lights, mods, chips, caravan cards and money), its count kept to 1..1000. It runs
  `player.AddItem` on the player's stand-in, the server's truth, as `give` does, so the
  game is told the usual way. Every spawn is logged with the account's name (the server
  window shows it). The answer is a notice ("Spawned 5 x Stimpak").
- **The window** (`nvf-play/src/gm_window.rs`): F7 opens it while playing, only for a
  player the server says is an admin; F7 or Escape closes it. What is typed is searched in
  every item's name, Editor ID and hex FormID (every word must match). Names that start
  with the search come first, then names that hold it, then the rest, up to 14 lines.
  Up/Down choose, Left/Right set the count (Shift: by 10), Enter spawns, and the window
  stays open. The search runs on the player's own forms: the server's plugins are the
  player's (§26.14), and the server checks the form again. The chat's Y does not open
  while the window has the keys.
- **Test aid** `NVF_PLAY_TEST_GM="<seconds>:<search>:<count>;..."`: asks for the first
  item the search finds, as if chosen in the window (for netbot-free live checks).
- **Checked** [observed 2026-12-05, build 07aeb6b, the run of §26.25]: GmTester (an admin
  by `admins`) "gm: the server says this player is a game master", "gm: 3972 items to
  search"; the aid `NVF_PLAY_TEST_GM="60:stimpak:5;..."` "finds Stimpak (00015169): 5
  asked", the server "gm: GmTester spawned 5 x Stimpak (00015169)" four times and the
  client's notice "Spawned 5 x Stimpak". The server's refusal of a non-admin was not
  reached: a real client sends no spawn unless the server named it an admin (the window
  and the aid stay shut), so only a forged client could ask; PlainTester sent none. The F7
  window was not drawn (headless clients). The same run's clients: "accounts: player 4
  loads the server's 10 plugins, the same bytes, and the game's 21 archives, the same
  fingerprints" (§26.24 still holds). The test build in the folder and
  `NVForever-online-test-07aeb6b.zip` are this build.
- **Not yet**: a mouse in the window; spawning beside the player (NPCs, `spawn`) from the
  window; a count typed as a number.

### 26.27 Hardcore, godmode and the GM window merged into online/p1-server (2026-12-05)

online/p1-server (68acb8e) was an ancestor of online/hardcore-god-0 (archives check
§26.24, Hardcore, XP multiplier and godmode §26.25, the game master window §26.26), so
it was moved forward to 561b677; no conflicts. The code is test build 07aeb6b's (only
this document differs since), which was live-checked and is the test build in the
folder; no new build. Not pushed (the owner: merge only for now).

### 26.28 World respawn, per object (R1) (2026-12-05)

The engine already does the original's cell reset (`fnv_game::respawn`): a cell the
player's loaded area takes in again after `iHoursToRespawnCell` game hours away (72 when no
plugin sets it) brings back its dead actors whose base has Respawn and refills its
respawning containers [documented: GECK wiki SetZoneRespawns, IsCellExpired,
Category:NPC; see `crates/fnv-game/src/respawn.rs`]. On a server some player is nearly
always somewhere: a busy cell never leaves every player's area and never resets. The
owner chose (2026-12-05) "a timer per object, not per cell": each NPC, container and lock
comes back on its own clock when nobody sees it. Stage R1 [design]:

- **Clocks** (`fnv_sim::respawn_clocks`): a clock per object, in GameDaysPassed, started
  when it leaves its authored state and saved with the world (`fnv_sim::Snapshot`, so in
  the world snapshot of §16.2): **died** (a placed actor whose base has Respawn, the cell
  reset's own rule `Game::respawns`, that died in play: the corpses the plugins lay out,
  Base Health 0 (`Game::starts_dead`), stay corpses [design: a first run gave 512 clocks,
  nearly all of them such corpses, Nightkin in the Rocket Lab among them, which would have
  stood up alive]; the cell reset keeps its own rule for them), **opened** (a placed container with Respawns whose
  contents a player changed, `stash`), **unlocked** (a lock placed locked, a door's or a
  container's, that was opened). The first event counts; a clock stops when its object is
  back by other means (a script's ResurrectActor or Lock). Every 2 s the server's game
  starts and stops them (`Game::scan_respawn_clocks`, `online/server/respawn.rs`).
- **When it comes back**: its clock has run `npc-hours`, `container-hours` or `lock-hours`
  (server.toml `[respawn]`, `--respawn-*-hours`; each `iHoursToRespawnCell` when empty) and
  no player sees it. Seen [design, a start]: indoors, a player is in the same interior;
  outdoors, a player in its worldspace stands within `see-distance` units (4096 by
  default, an exterior cell's width) of its authored place, or, for an actor, of where its
  body lies. No line of sight is worked out yet.
- **How it comes back** (`fnv_game::object_respawn`): an actor as the cell reset brings it
  back (`Game::recreate`: alive at its authored place, its leveled pick and inventory
  rolled again, its level fixed again), its corpse taken away on the server and on every
  player's game (`cell_resets.rs`: the guest sees the host's Life go from dead to alive,
  `respawned_npcs`, `Game::came_back_on_host`); a container back to its authored contents
  and lock (`World::reset_container`); a lock locked again at its placed level and key, a
  door it closes put back open or shut as placed (`World::relock_as_authored`). The
  object's own OnReset block runs [hypothesis: the cell reset's OnReset for the one
  object]. A reset actor's or container's rows in the database are forgotten
  (`nvf_store::Op::ForgetItems`): a restart does not put the looted contents back on the
  new ones. One log line a reset: `respawn: <name> <ref> (<cell>) back alive at its place,
  73.0 h after it died`.
- **Merchants and quest NPCs** are not set apart (owner, 2026-12-05: they are mortal): the
  plugins' Respawn flag decides for them as for anyone.
- **The cell reset stays** for cells nobody is in, and the two never reset one object
  twice: an actor or container whose authored cell is outside every loaded area waits for
  the cell reset ("its cell is not loaded"; no longer since §26.197: it is reset by its own
  clock there too), and a cell reset stops the clocks of what it
  made anew (`Game::recreate`, `World::reset_containers`). Locks are only reset here (the
  cell reset leaves them). An encounter zone with "Never Resets" resets nothing either way.
- **Zone level** (`zone-level`, `--zone-level`): `min` (the default) gives an encounter
  zone entered for the first time its minimum level instead of the level of whichever
  player's area loaded it first (`Game::zone_level_min`; a zone with no minimum is at level
  1, one that matches the player below its minimum keeps 1); `first` keeps the original's
  rule. A zone's level, once set, stays (the original's).
- **Commands** (console and window): `respawn` lists the running clocks, the soonest
  first, with what holds a due one ("a player sees it", "its cell is not loaded", "its zone
  never resets"); `respawn now <reference>|all` brings them back now, seen or not. `time`
  prints the game's date and hour; `time +<hours>` moves the server's clock on
  (`World::advance_hours`: merchants restock, the clocks, cell resets and scripts' timers
  run out), and the players' games take the new time (`take_clock`); `time <hour>` as
  before.
- **Checked** [observed 2026-12-05, release-quick build of this branch]: clippy (`-D
  warnings`) of fnv-sim, fnv-game, nvforever and nvf-store; the engine's tests not run (the
  owner's wish). A server in Goodsprings (the 10 masters, `container-hours = 24`,
  `lock-hours = 48`, npc-hours the plugins' 72) with netbots, driven by
  `NVF_SERVER_TEST_COMMANDS`. Run 1, 3 bots 9000 units apart (cells (-20,-2), (-18,-2),
  (-16,-2)): `run 00157B38.Kill` (a coyote, VSpawnTier1CoyoteMed, Respawn through its
  template's Base Data) and `time +73`: "respawn: VSpawnTier1CoyoteMed 0x00157B38 back alive
  at its place, 73.1 h after it died" (its cell loaded, 7364 units from the nearest bot);
  the coyotes killed in cells no area held "due, waits: its cell is not loaded"; corpses in
  Never Resets zones "waits: its zone never resets". That run also gave 512 clocks, nearly
  all corpses laid out by the plugins: those are left out since (above). Run 2, one bot in
  Goodsprings, `see-distance = 4500`: the doors 0010901D (RamshackleScrapDoor01, 5044 units
  away) and 00109040 (OffDoorMetalStatic, 4099 units away), both `GetLocked` 1, unlocked by
  `run <ref>.Unlock`; a bighorner without Respawn killed: no clock (3 clocks in all). After
  `time +49`: "RamshackleScrapDoor01 0x0010901D locked again, 49.1 h after it unlocked",
  `GetLocked` 1; 00109040 "due, waits: a player sees it", `GetLocked` 0; after `bots stop`
  "OffDoorMetalStatic 0x00109040 locked again", `GetLocked` 1. `time` and `time +<hours>`
  answered with the date and GameDaysPassed. Not checked live: a container's clock (it is
  started by a player's take through the shared containers, which netbots do not do), a
  revived actor's corpse going on a real player's game, the zone's minimum level (nothing
  logs a zone's level on the server), a restart with clocks in the snapshot.
- **Not yet** (R2, R3): taken loose world items coming back, the cleanup of dropped items
  and of bodies that do not respawn, per-plugin overrides (`content/respawn.toml`), quest
  camps with a cooldown, line of sight.

### 26.29 World respawn R2: taken items, dropped items, bodies that stay dead (2026-12-05)

The owner said go for R2 (2026-12-05) on top of §26.28, and confirmed that the corpses the
plugins lay out (Base Health 0) never get a clock. [design] throughout:

- **Taken items come back** (`items = on|off`, off by default, as players would farm
  them; `item-hours`, `iHoursToRespawnCell` when empty): an authored loose item reference
  (placed in a plugin, not persistent, no script of its own, not a quest item:
  `World::is_quest_item`) that is gone from the world (`deleted`: picked up) gets a
  **taken** clock; run out and unseen, it lies at its placed spot again with its placed
  count (`World::put_back_as_placed`). Its state is kept (not dropped), so the
  replication stream sends the players its `Enabled` again. It cannot double an item: the
  taker keeps what it took (its character's rows), and the world's reference was gone
  until then; no row of the database holds a loose world item.
- **Unique NPCs come back** (`unique = on|off`, **on by default**; `unique-hours`, 72
  game hours; the owner confirmed it 2026-12-05 after Easy Pete never came back): a
  placed actor (ACHR/ACRE in a plugin) whose base has no Respawn flag that died in play
  gets a **died (no Respawn)** clock; run out and unseen, it comes back at its authored
  place as a Respawn actor does (`Game::recreate`: factions, script, packages and
  inventory as authored), its rows forgotten. Never a corpse the plugins lay out, never a
  run-time actor. The original's cell reset does not bring these back, so they do not
  wait for it. Quest scripts that test such an actor's death may see it alive again
  [hypothesis: a stage already set stays set; a test made later reads it alive].
- **Bodies that stay dead** (`corpse-cleanup-hours`, 72 game hours, 0 keeps them): an
  actor that died in play and will not come back (with `unique` off a placed one without
  Respawn; always one a script or `spawn` made) gets a **corpse** clock; run out and unseen (where its body
  lies), it is taken out of the world (`deleted`) with what it still carries, and its
  rows are forgotten as in §26.28. Not a player's stand-in (its own `corpse-minutes`), not
  a persistent reference (a named NPC's body may hold what a quest needs), not a corpse
  the plugins lay out.
- **Dropped items go** (`dropped-minutes`, 30 real minutes, 0 keeps them): a loose item
  made at run time that a player dropped (`player_drop`) or a dying actor dropped
  (`dropped_by`: its weapon) goes once it has lain that long unseen, with a line
  `respawn: dropped <item> <ref> cleared, 31 min after it was first seen lying`. Real
  minutes from when this run first saw it lying: not saved, a restart counts again.
- **`respawn`** lists the new clocks with the others ("was taken", "lay dead", "died (no
  Respawn)") and the
  dropped items lying ("N dropped items lying (the oldest M min)"); `respawn now` brings
  back or clears the clocked ones as the others.
- **Checked** (2026-12-05, release-quick d721ae5, server + one netbot near Goodsprings,
  `items = on`, `item-hours = 10`, `unique-hours = 30`, `see-distance = 4500`): spare parts
  0x0016AF13 (unseen) and 5.56 mm rounds 0x00177D3C (3344 units from the bot) taken by the
  bot's stand-in got **taken** clocks; after `time +31` the parts lay at their place
  again, the rounds waited "a player sees it"; Easy Pete 0x00104C80, killed, got a **died
  (no Respawn)** clock, waited while the bot stood near, and came back alive at his place
  with the rounds once the bot left [observed]. A raven 0x0014C44A killed got no clock: its
  own script marks it for delete when it dies [observed]. **Not checked live**: dropped
  items (a netbot cannot drop; `player_drop` comes only from a real client, `dropped_by`
  from a death in combat), corpse cleanup (no non-persistent actor without Respawn or
  self-deleting script was at hand; a spawned one's reference is not known in advance),
  the database rows forgotten, a restart with clocks saved.
- **Not yet** (R3): per-plugin overrides (`content/respawn.toml`), quest camps with a
  cooldown, line of sight.

### 26.30 The level-up as a notice, taken with C or a click (2026-12-05)

The owner: the level-up window "comes up by itself and takes the controls, which is bad
online"; it should show at the bottom as a notice, a click on it open the window, and C
too. [design] In an online server's player's game (`levelup_notice::LevelUpNotice::on`,
set by `online::client` while the server is heard; a game alone keeps the menu opening
by itself):

- The meter's LEVEL UP and its sound come as before (`xp_meter::level_up`); then, instead
  of waiting for the fight to end and opening the menu, a notice stands at the bottom of
  the screen (`nvf_play::levelup_notice`): "LEVEL UP: press C or click here to choose
  skills and perks", with the count when more than one level waits. It stays until the
  player takes it, through fights and menus, whatever the delay.
- C (not while the chat, the game master window or the console has the keys) or a click
  on the notice (the pointer is out with the live Pip-Boy) takes the level-up as before
  (`experience::level_up`: the level goes up by one, the menu opens); the live Pip-Boy is
  put away first; in another menu the press does nothing. After the menu's Done a second
  level earned shows the notice again.
- **The server's flow is the same**: the level is raised only when the player takes it,
  so nothing waits ahead of the server (§26.13's hold starts at that moment, as before)
  and the menu's answer (`Progress::LevelUp`) is judged by the server as before. No
  protocol change.
- C is not a rebindable control (as F7 is not); it is bound to nothing else by default.
- Test aid `NVF_PLAY_TEST_LEVELUP_NOTICE=<seconds>[,...]` presses C (real seconds).
- **Checked** [observed 2026-12-05, build e5e999a (online/test-levelup: this change with
  world respawn §26.28/26.29), release-quick]: clippy (`-D warnings`) of nvf-play and
  nvforever clean; the engine's tests not run (the owner's wish). A server (its own home,
  FalloutNV.esm) and one windowed client that registered and made its character
  (`NVF_COOP_TEST_SHEET`); `run on Checker RewardXP 400` from the server: the client
  "levelup notice: on (an online server's player)", "xp: +400 XP from the server", "levelup
  notice: 1 waiting", "xp meter: LEVEL UP (1 -> 2)", and no level-up taken by itself for
  the 35 s until the aid pressed C: "levelup notice: asked (test aid
  NVF_PLAY_TEST_LEVELUP_NOTICE)", "xp: level up taken from the notice: level 2", "levelup:
  menu open, level 2, 13 skill points, perk due"; with `NVF_PLAY_TEST_LEVELUP` the 13
  points to Guns and a perk, "levelup: done, level 2", and the server "Checker reached
  level 2 (the server's rules)", its character kept at level 2. The owner saw the notice
  on screen and found it right. For such checks: `--run-seconds` turns on the aid that
  closes script-opened menus after 0.25 s, which closes the level-up menu too (its level
  then parts from the server's and the notice comes back); set
  `NVF_PLAY_TEST_SCRIPT_MENUS=60` (or `off`). Not checked: the click on the notice.

### 26.31 World checks: rises, carried objects, fires, falls, needs and limbs (2026-12-05)

The owner's audit items 8, 9 and 10 (2026-12-05: "это можно сделать"). [design] throughout;
each refusal is a `Checks::refuse` line and a `refused-<kind>` audit row as in §26.21.

- **Rises (item 9)**: the move check (`authority::check_move`) now looks up as well as
  across. A move that rises more than a jump and a climb allow (`JUMP_RISE` 185 units, then
  `CLIMB_SPEED` 600 units/s) is refused ("rise"), and a player more than `GROUND_GAP` (48)
  units above the server's floor (`floor_below`: a ray down through its own physics, actors
  left out; none in water or over nothing) that has not dropped `HANG_DROP` (200) units in
  `HANGING` (2 s) is refused ("hang"). A refused move pulls the player back (the notice now
  says "too fast, through a wall or up in the air").
- **Carried objects (item 10)**: a `Carry` (grabbing a world object) is judged by
  `checks::judge_carry`: within `CARRY_REACH` (the drop reach) of its stand-in, a loose
  object (an item, or a body the server's physics moves), never a living actor or a door;
  a refused one is sent back where the server has it.
- **Grass fires (item 10)**: a `GrassLanded` is judged by `checks::judge_grass`: within
  `GRASS_REACH` (4000 units) of the stand-in, and from something burning the player holds,
  has in hand or spent lately (`Hits::has_spent`; an explosive, enchantment or projectile
  with a weapon in hand counts as a blast).
- **Campfires (item 10)**: a player's lit campfire is taken only within `PICK_REACH` of
  its stand-in (kind "campfire").
- **Falls (item 8a)**: the server takes fall damage itself. A fall of more than a jump that
  ends in a taken move is measured from its highest point; the damage is the game's
  (`FallRules`, × the fall-damage multiplier), dealt to the stand-in with a leg hit
  (`fall_leg`), none in godmode. Log: `falls: player N (who) landed from H units: D fall
  damage on the server, health X/Y, leg L at C`. The player's own Hurt for the same fall
  (within `FALL_HURT_WINDOW`, 3 s) is counted against it, so it is not taken twice; a game
  that never reports its fall is still hurt.
- **Needs (item 8b)**: the server keeps each player's radiation, hunger, thirst and sleep
  (`server::needs`, ownership `Part::Values` now the server's). In Hardcore they rise on
  the stand-in at the game's rates (`Game::need_rate`). A player's report is taken only
  where it is possible: radiation no lower than the server's and no more than `RAD_RISE`
  (20) a second above it; thirst lower only near placed water (`drink_waters`); sleep lower
  only near a bed (FURN); hunger never lower (eating comes through the server's own item
  use). Values not taken are logged (`needs: player N (name)'s <need> V not taken (the
  server's W): why`) and the player is told the server's (`needs` in CharSync), also every
  30 s in Hardcore.
- **Limbs (item 8c)**: the limb damage a player's hit does to an NPC is the server's: the
  game's limb rules on the part it hit, scaled by the share of the damage the server took
  (`hits::server_limb`), not the player's figure.
- **Test aids** (`NVF_COOP_TEST_FORGE`): `rise:N` (N units added to each sent height),
  `carry:<ref>` / `farcarry:<ref>`, `grass:<item>` / `fargrass:<item>` (5000 units off),
  `campfire:<ref>`, `needs:a:b:c:d` (rad, hunger, thirst, sleep sent).
- **Tests** (written, not run, as the owner asked): a rise and hanging refused; carry and
  grass judged; needs merged and read back; a limb's damage the server's; `SyncBody` with
  needs.
- **Pull backs from the air**: a player refused for hanging goes back to where it left
  the ground (its last taken move before it was aloft), a rise is judged while settling
  after a pull back too (only a teleport's jump is free of it), and an arrival more than a
  jump above the spot the server sent it to is not taken as one (it is judged as a move).
  All three were found by the live check below: without them a steady flight up was
  pulled back to a spot already in the air and went on from there.
- **Checked** [observed 2026-12-06, release-quick e4c56e4 (with §26.28-26.30 merged), the
  owner's Steam Data (now on E:), a server, 2 netbots and one headless player in the
  Prospector Saloon, `NVF_REPORTS=0`]:
  - `carry:00104C6D`: "carry refused: Trudy 0x00104C6D: a living actor"; `farcarry:0016AF13`:
    "Scrap Metal 0x0016AF13: not in the player's space"; `grass:0000434F` (the 10mm pistol
    held) lit: "1 burning landing(s) of the guests"; `fargrass`: "5000 units from the player,
    more than 4000"; `campfire:0016AF13`: "campfire refused: 0x0016AF13: not in the player's
    space".
  - `needs:900:0:0:0` then `needs:0:0:0:0` (not Hardcore): the 900 radiation taken, the 0
    after it refused once a minute: "radiation 0 not taken (… the server's 900): radiation
    falls only by what the server sees used".
  - `rise:300` (300 units a second up from the game's first state): before the fixes above,
    "2.0 s in the air, 12885 units above the ground, not falling" and pull backs that crept
    up (15883, 20016, 21339, 44398); after them the arrival is not taken and the player is
    pulled back to the floor every 5 s (`(-337, -171, 3456)`) for the whole run.
  - An honest join after the fixes: "the server put it there" at z 3457, no move refused.
  - Not checked live: the server's fall damage (no fall in a test aid: a headless player
    does not jump), Hardcore needs rising, the limb share of a hit, honest carrying.
- **Not yet**: fire, traps and hazards are still the player's Hurt (within `HURT_MAX`);
  the needs' stage effects are not applied on the stand-in, the world's radiation is not
  run on the server, sleep hours near a bed are the player's, eating a corpse (cannibal) is
  not seen; the player's own limbs from its world (traps) are not synced and limb
  conditions are not sent to the player; a blast's chain from the weapon is not followed
  for grass; where the server's collision differs from the player's (unloaded meshes) a
  false "hang" is possible.

### 26.32 Server events: a dungeon door on a schedule (2026-12-06)

The first server event (owner, 2026-12-06, through the coordinator): a dungeon whose door
opens every so often, every player's chat warned before it opens and before it closes,
the door open for a while, then shut again, and the dungeon's guards and loot made anew
at each opening. Built on online/world-checks-0 (which holds the world respawn, §26.28-29,
whose `fnv_game` code the reset reuses). [design] throughout:

- **The rules** are a file of their own (server.toml's `events`, `--events <file>`, the
  template `tools/online/events.toml`; `online::server::events`): one `[name]` block an
  event, `door` (an Editor ID, a load-order FormID, or `plugin.esp:<FormID in the plugin>`
  for a door without an Editor ID), `cell` (the dungeon; empty: where the door leads),
  `every` / `first` / `open` (real minutes: opening to opening, start to the first opening,
  how long it stays open), `warn` / `close-warn` (the minutes before at which the chat is
  told), `on-close`, `reset`, `name` and the words said (`say-*`, with `{name}` and
  `{minutes}`). An error in the file (an unknown key, `open` not less than `every`, no
  door) stops the server with its line, as server.toml does; a door or cell not found in
  the load order is logged and that event alone does not run.
- **The owner's dungeon**: `abbunker.esp`'s interior `bunkermultiplayer1` (13 turrets and
  a robobrain of the Enclave, 22 containers), entered by the BarracksDoor 0x0400096B in the
  plugin (no Editor ID: `abbunker.esp:00096B`) in the Mojave near Goodsprings, its other
  side 0x04000969 [observed: fnvtool world refs and esm decode of the owner's plugin,
  2026-12-06]. Raiderbase.esp's `raiderCave` is the other candidate; one block each would
  run both.
- **Shut and open**: shut is a lock only a key opens (level 255) with no key, set on the
  door outside in the server's world, so every player's game is sent it (the lock is
  replicated with its level). The server's checks already refuse a key-only lock without
  its key (§26.20: the door, the unlock, the way through the door); a player's game no
  longer opens a key-only lock for anyone under `unlock = doors` either
  (`fnv_sim::World::activate`, which matches the server's own check: before, such a door
  opened on the player's screen and the server refused the way). The door inside gets a
  lock of its own, open (a load door without a lock of its own reads its other side's,
  `World::lock_source`), so the way out is never shut. Open is the outside lock opened; its
  respawn clock (an authored lock's, §26.28) is stopped while the event holds it.
- **The players inside** (`on-close`): `out` (the default, my choice) moves every player
  still in the cell out by the door when it shuts (`Life::SpawnAt` to where the door inside
  leads, `authority.expect` so the move is not refused, a notice), as the original moves
  the player through a load door; with `stay` they stay and leave by the door inside when
  they like. Either way the players still inside at the next opening are moved out first,
  so nobody sees the guards stand up round them and nobody keeps a dungeon to themselves.
- **Made anew** at each opening (`reset = on`, the default; `fnv_game::Game::reset_dungeon`,
  at once, whatever the clocks, the cell loaded or not): every placed actor of the cell
  that died in play comes back alive as authored (`Game::recreate`, Respawn flag or not;
  never a corpse the plugins lay out), every container goes back to its authored contents
  and lock (`World::reset_container_any`, the Respawns flag or not: these are the dungeon's
  loot), taken authored loose items (not quest items) lie at their places again, opened
  authored locks are locked again, and the loose items players or the dead dropped there
  go. Their respawn clocks stop; the database rows of the actors and containers made anew
  are forgotten (§26.28); the corpses go on every player's game (`cell_resets`); the
  references' OnReset blocks run as a cell reset's.
- **The chat**: each warning, the opening and the closing are a line on Everyone from
  "Server" and a notice to every player, logged `event: said to N players: ...`. Only the
  nearest warning due is said (a server started late skips the larger ones). The words
  are English by default (our own, LEGAL.md); the owner's server may write them in its
  players' language.
- **Commands**: `events` (each event: shut or open, the minutes until it changes, the
  players inside), `event open|close <name>` (now, for a check or a special opening; the
  schedule goes on from the planned times).
- **Not kept**: the schedule is real time from the server's start, not saved; a restart
  shuts the door until `first`.
- **Checked** [observed 2026-12-06, release-quick 2120d2d]: clippy (`-D warnings`) of
  nvforever (all targets), fnv-game and fnv-sim; the engine's tests not run (the owner's
  wish). A server with the 10 masters and abbunker.esp, `unlock = doors`, the template
  event at test times (`first` 0.75, `open` 1.5, `every` 3 minutes, warnings at 0.5) and
  the template presets, two netbots: the door found (0x0A00096B into bunkermultiplayer1),
  `GetLocked` 1 while shut, 0 while open, 1 again after; each warning, opening and closing
  said to the 2 players; two turrets (0x0A00099B, 0x0A00099C) killed while open came back
  at the next opening (`GetDead` 1, then 0: "2 guards back alive, 19 containers refilled,
  19 containers given loot from presets"); a safe 0x0A000A0A held 0 caps before the event
  and 191 after (the `safe` preset). **Not checked live**: a player moved out (netbots
  walk the Mojave whatever the server says: none was ever inside), a real player's game
  shown the door shut (the key-only lock refused by `activate` under `unlock = doors`),
  dropped items cleared.

### 26.33 Loot presets: random loot in an event's containers (2026-12-06)

The owner asked (2026-12-06) for random loot in the dungeon's crates, and liked presets.
Of the bunker's 22 containers, the 8 Enclave crates already roll leveled lists (their base
holds LootAmmoEnclave100, LootMinePulse15, LootMinePlasma25), which the reset of §26.32
rolls again at each opening; the 8 lockers, 2 safes and the duffle bag are empty bases
(LockerEnclave01Empty, LootSafeEmpty, NVDuffleBagContainerEmpty) [observed: fnvtool esm
decode, 2026-12-06]. [design]:

- **Presets** (server.toml's `loot`, `--loot <file>`, the template `tools/online/loot.toml`,
  `online::server::loot`): a `[name]` block each, an item a line `<form> [count or a-b]
  [chance%]` (an Editor ID or FormID; a leveled list is rolled by the game's own AddItem).
  Without `picks` each line rolls its own chance; with `picks = a-b` that many lines are
  drawn, none twice, the chances as weights. An error in the file stops the server with its
  line.
- **Which containers** (events.toml's `loot = <container>: <preset>`, a line each): a base
  (every container of it in the dungeon) or a placed one (`plugin.esp:<FormID>`, which wins
  over its base's line). At each opening, after the reset, each such container is emptied
  (`RemoveAllItems`) and given a roll (`AddItem`), as console lines on the server's game,
  so leveled lists, the containers' replication and the shared containers' views work as
  for any script's AddItem. A preset or form not found is logged and left out.
- **Random source**: the server's own (xorshift seeded from the clock), not saved.
- **Fixed** (2026-12-06, the owner's playtest: the loot "worked strangely"): the rolls
  went in as console lines, and a FormID of digits only reads as a number there
  (`00015169`, the Stimpak, was no form), so a container kept at most the rolls whose
  FormIDs have a letter (caps, electron charge packs) and the lockers kept nothing
  [observed: the owner's server log, lockers "0 stacks here"]. The rolls now go into the
  world itself (`World::remove_all_items`, `add_item`, a weapon or armour at AddItem's
  99.9%); a live run gave each container exactly what its roll logged (GetNumItems 3, 3,
  2, 3, 1). Also, a warning due within a round of a larger one (a first opening 5 minutes
  away with a 5-minute warning) was said twice: a 1.5 s slack makes it once.
- The template gives the bunker four presets (Enclave ammunition, medicine, weapons, the
  safes' caps), our own choice of vanilla FalloutNV.esm items; the owner tunes them.

## 18. Containers and prediction

### 18.1 Containers: one copy, first come first served

The owner, 2026-11-26 (D10): "shared: one instance on the server, whoever takes it
first gets it". Co-op's rule is the opposite: each player rolls and loots its own copy
of every container and corpse (`online-replication.md` §6.4, owner 2026-11-07). On an
online server [design]:

- **Every container and body is one, on the server**: the world's containers, NPCs'
  bodies, players' bodies (D5), dropped items. The server rolls its leveled contents once,
  as solo does; every player sees the same contents.
- **Taking is asked, not done.** The client sends "take `count` of `item` from
  `container`"; the server checks that the player stands within activation distance
  plus a margin, that the item is still there in that count, that the container is not a
  locked or owned one the player may not take from without a crime (`crate::crime`'s
  rules), and moves the item in one transaction of §16's database. Two players asking for
  the same item: the first request the server reads wins; the second is answered "gone".
- **Putting in** is asked the same way (a player's own items only).
- **An open container is watched.** While a player has a container's menu open, the
  server sends it each change of that container's contents by anyone, and the menu
  updates (an item another player took leaves the list, with a corner message).
- **Refilling** [design; built in §26.28]: a world container with Respawns that a player
  changed refills on its own clock, `container-hours` game hours after the first change
  (`iHoursToRespawnCell`, 72, by default), once no player sees it, in a zone that resets;
  the original's cell reset still refills the containers of a cell no player's area held
  for that long. Players' bodies and dropped items never refill: they go after
  `corpse_minutes` (§11.1).
- **Stored**: every item in a container is a row of `items` (§16.2), owner the container;
  the world snapshot keeps the rest of the container's state (open, locked).

### 18.2 Prediction

Co-op today: each game decides where its own player stands and sends it; the others'
actors are drawn interpolated [observed: `online-replication.md` §6.3, about 10 Hz, drawn
between the last two states]. Nothing is predicted or rolled back, so a client could
send any position. [design] On an online server:

- **The player's own movement is predicted and reconciled.** The client moves its player
  at once and sends its inputs, each with a frame number. The server runs the same
  movement (`rapier3d` with `enhanced-determinism`, the engine's controller) and answers
  every 50-100 ms with the position it got for the last input it ran. A client off by
  more than a small threshold takes the server's position and replays the inputs not yet
  answered; a small difference is pulled in over a few frames. Needs the server's
  physics in every area with players (P8); until then the server checks speed only
  (§9.3, P6).
- **Everyone else is interpolated**, about 100 ms behind, between the last two states
  received; extrapolated only across a short gap in packets.
- **Shots: drawn at once, decided by the server.** The client shows the muzzle flash, the
  sound and the hit marker at once; the server decides the damage with lag
  compensation: it puts the targets back where the shooter saw them, at most 200 ms back
  (a setting), and checks the hit there (§9.3's checks). A hit it refuses does no damage.
- **Items: shown at once, held until answered.** A taken item shows in the inventory at
  once, marked pending: it cannot be dropped, sold, traded or used until the server
  answers. "Gone" takes it out again, with a corner message. Bartering and trading
  between players are never predicted.
- **Doors, activators and conversations wait** for the server's answer (one round trip,
  tens of milliseconds).

## 19. Story co-op and the network core

The owner, 2026-11-26: give up story co-op as a mode of play, and split the code. Story
co-op is the original game's story shared by 2-4 friends; the network core is what an
online server is built on. [design] They are split so a change for the server cannot
break story co-op and needs none of its checks, and so story co-op can be dropped whole
once it stands apart.

### 19.1 The map

| | Story co-op (off on a server) | Network core (the server needs it) |
|---|---|---|
| `fnv-game` | `coop_joint` (joint progression), `coop_prereqs`, `coop_uniques`, `coop_rewards` (the host's quest rewards and hand-outs), `coop_story` (the host's story on a guest), the story holds and story gear in `coop.rs` | `coop.rs` (the other players, `CoopPlayer`), `coop_kills`, `coop_perks`, `coop_services`, and the server's own: `online_fns`, `personal`, `players`, `quest_gate`, `remote_talk` |
| `nvf-play` | most of `coop_progress`: rewards and hand-outs, joint progression and its question, shared saves, everyone down loading the last shared save, a returning player's catch-up | `coop_audio`, `coop_companions`, `coop_downed`, `coop_heads`, `coop_social`, `coop_subtitles`, `coop_tables`, `coop_talk`, and `coop_progress`'s server messages (kill credit, `OnlineReward`, `PlayerChange`, `Talk*`) |
| `nvforever` | `coop/story.rs` (the host's quest states sent to guests), `coop/scene.rs` (the host's script scenes, story prompts) | `replication`, `areas`, `far_combat`, `revive`, `campfires`, `characters`, `leave`, `syncing`, `rejoin` (until spawn points, §11.1) |

### 19.2 Steps

1. **One switch** (built 2026-11-27): nvforever's `coop::story_coop` is false on an online
   server and on its clients (their host's state carries `GHOST`), true in co-op. It is
   handed on as `Game::story_coop` (the story holds, story gear and joint progression
   return at once without it), `CoopProgress::story_off` (nvf-play takes no story message,
   shares no rewards, sends no joint choice, keeps no catch-up; the joint question, shared
   saves and everyone-down loads do not run) and as the run condition `story_on` on
   `story::share_story` and `scene`'s systems. It replaces the checks spread before it
   (`coop_rewards` off on a server, P5b).
2. **Story co-op in modules of its own** (built 2026-11-27): `fnv_game::coop` keeps the
   other players (`CoopPlayer`, the guests' lines, the nearest player, `as_player`); the
   host's quest and story view (`HostQuest`, `HostStory`, `story_view`), the story holds
   (`story_npc`, `story_gate`, `StoryWait`, `story_speakers`), story gear and the
   add-ons' checkpoints moved to `fnv_game::coop_story`, named in `coop` too so their
   paths stand. `nvf_play::coop_progress` keeps the mailbox, the role and the network
   core's messages; the returning player's catch-up (`Returns`), hand-out lines, shared
   saves, everyone down and alone down, and the joint question moved to
   `nvf_play::coop_story` (494 lines; `coop_progress` 916, was 1387). Still mixed:
   `take_inbox` and `rewards` handle story and core messages in one match, story's
   behind `story_off`; they part with step 3.
3. **An optional part of the build**: skipped. About 120 places named story co-op's
   modules and `Game` fields, so a Cargo feature meant gating all of them and keeping
   two builds; with the mode given up, the owner chose to remove it instead (2026-11-28).
4. **Removed** (2026-11-28). `fnv-game`: `coop_joint`, `coop_prereqs`, `coop_uniques`,
   `coop_rewards` and `coop_story` gone, with their `Game` and save fields (the claims,
   the host's quest and story view, the story holds, story gear, the add-ons'
   checkpoints, the reward ledger) and the switch of step 1; the reward a server's
   player takes is `online_fns::take_reward`. `nvf-play`: `coop_progress` keeps the
   mailbox, kill and hit credit and the server's messages (287 lines, was about 920);
   `coop_story` gone; a guest's Pip-Boy lists its own quests. `nvforever`: `coop/story.rs`
   and `coop/scene.rs` gone (`beside_slot` moved to `coop/rejoin.rs`), and the host's
   active quest, story and scenes heard are left. `fnvtool coop` keeps `online-quests`.
   The tests of story co-op went with it (four files of `fnv-game`, and the story tests of
   the others). Kept: the network core, the replication a server is built on, a guest's
   own quests (`guest_own_quests`), the guests' service lines and doctor, kill credit,
   co-op perks, split screen. The protocol still carries story co-op's message kinds,
   which nothing sends or takes; they go in a step of their own.
5. **The protocol** (right after step 4): `nvf_coop` protocol 144 neither sends nor reads
   the host's quest, scene and story (message kinds 11, 24, 25; `QuestView`, `SceneView`,
   the `story` module), shared progression's rewards, saves, reloads, hand-outs, ended
   quests, joint stages and catch-up (`Progress` tags 0-8 and 11), nor a checkpoint's
   replication effect (6). The numbers stay unused, so an older game's message is
   dropped as unknown. Shared progression keeps kill and hit credit and the server's
   messages (tags 9, 10, 12-15, 17-19).

## 20. A server with no player of its own

The owner, 2026-11-26: "when do we give up the ghost host?" The ghost (§3, P1) is the
server's own player: undetected, unhurt, drawn by no one. [design] It holds up three
things, and goes when each has a replacement:

1. **Scripts with no subject that name `player`** (a shared quest's script, a world
   object's GameMode, §5.1): their `0x14` is the ghost today, a harmless target.
   Replacement: on a server, `0x14` with no subject is nobody: a call on it does nothing
   and is logged once per script and function; an expression reads 0. The subject map
   of P5b (`Exec::ref_value`) is where it goes. Many quests are run to see that none
   stalls on it (the keep list's 120 first).
2. **The world loads around the player**: cells, AI and physics around `PLAYER_REF`,
   the ghost at the start place; players far off are held up by co-op's areas
   (`coop::areas`). Replacement: the server loads and runs areas around each real player
   only (P8, §10).
3. **Where a joining player appears**: beside the host, the ghost. Replacement: the
   spawn points and first-join list (§11.1, P7).

Besides: the server is the game's window hidden, drawing frames around the player; with
no player it runs headless, with no window or rendering (P8). And the code that takes a
player for granted, the 924 uses of `PLAYER_REF` the guard counts (§5.4), is checked for
what it does with none: most of it is the player's own state and view, which a server
never reads; the rest is found by running the server with the ghost gone.

Order: spawn points (P7), then `0x14` with no subject as nobody, then areas around the
players and the headless run (P8), then the ghost removed (phase G). Splitting story
co-op out of the network core (§19, owner 2026-11-26) helps: code written for a host
that plays goes with story co-op.

## 21. Lessons from FOnline

The owner, 2026-11-27, pointed at a checkout of FOnline (`D:\Мусор8online-master`), an
online engine for Fallout 2-like games, MIT-licensed (2006-2022, Anton Tsvetinskiy), not
Bethesda's: its server's design was read for ideas, from its headers (`Source/Server`,
`Source/Common`); no code was copied [observed 2026-11-27: the README holds build notes
only; no `docs` folder]. What it does and what this design takes from it:

1. **A player is a connection that controls a body** [observed: `Player`, with
   `GetControlledCritter`, `SetControlledCritter`, and the server's
   `SwitchPlayerCritter`; NPCs are the same `Critter` with no player]. The server has no
   player of its own. Taken: the goal of phase G (§20), and for P7 a character is the
   server's own entity, kept in its database, that an account's connection takes control
   of, not a copy a client sends (P7's first step sends one; it is the bridge until the
   server holds inventories).
2. **Properties carry their replication** [observed: `Properties.h`, a property is
   `Persistent` (written to the database), `Synced` or `PublicSync` (to its owner, or to
   everyone who sees it), `ModifiableByClient`, `ServerOnly`]. What is stored, whom it is
   sent to and what a client may change follow from the flags. Taken (P6): §16.2's
   tables get a column of the same three questions for each part of a character and an
   item, and
   P6's checks refuse a client's change to anything it may not change. Today each kind of
   change has a message of its own (`PlayerChange`, `OnlineReward`, `TalkView`…).
3. **The database is documents, changes written in batches** [observed: `DataBase.h`,
   collections of documents keyed by id, `Update(collection, id, key, value)` per
   property, `StartCommitChanges` and `WaitCommitChanges` committing a tick's changes
   together off the main thread, a `RecoveryLog` for a crash, back ends MongoDB, UnQLite,
   JSON, memory]. Taken for P7: a frame's changes are gathered and committed in one
   transaction on a thread of their own (§16.1 said so; the first step writes at once),
   characters kept by part rather than as one blob, and the storage interface kept narrow
   enough that another back end can sit behind it.
4. **What a player is sent is what its body sees** [observed: `Critter` keeps the critters
   it sees and those that see it, in three groups by distance, and the items it sees; a
   player is sent those]. Taken for P4: interest by sight and distance per player, which
   also ends a debt of P5b: a conversation's view goes to every guest, not to its player
   alone.
5. **Every remote call is checked before it runs** [observed:
   `RemoteCallValidation`, inbound call data validated against the engine's metadata].
   Taken for P6: each message a client sends has a check of its own (form, ranges, the
   player's right to it); one that fails is dropped and logged.
6. **Locations are instances** [observed: `Location`, a group of maps made and finished
   whole, `OnLocationInit`, `OnLocationFinish`]. Taken (D12, ruled 2026-11-27): player
   houses, clan bases and dungeons are instances (§22).
7. **Scripts hear the server's events** [observed: `OnPlayerLogin`, `OnPlayerLogout`,
   `OnMapCritterIn`, `OnMapCritterOut`, `OnCritterItemMoved` and others]. Taken: §8 gets
   events for a server's scripts beside its functions, a player joining or leaving, entering
   or leaving a cell, picking up or dropping an item, so a plugin need not poll in
   GameMode as P3's sample does.

Not taken: the isometric hex maps and their tools, AngelScript and Mono scripting; the
data, the world and the scripts stay Bethesda's.

## 22. Instances: houses, clan bases, dungeons

The owner, 2026-11-27 (D12): players and clans have bases and houses of their own, and
dungeons can be instances too. [design] An **instance** is a copy of one or more interior
cells with a state of its own, kept apart from the shared world:

| Kind | Owner | Who may enter | Kept |
|---|---|---|---|
| House | A character | Its owner and whom it lets in | Always, with its furniture and containers |
| Clan base | A clan | The clan's members (by rank) and whom it lets in | Always |
| Dungeon | A group of players entering together | The group | Until it is left empty for a while, then made anew |

- **Entering**: a door (or a teleport) that a server's setting or plugin marks as an
  instance's leads the player into its owner's copy, made on first entry from the cell's
  records: the same cell FormID, a state of its own (placed references, containers,
  enabled and disabled, what scripts changed). The shared cell of that FormID, if
  anyone may reach it, is untouched.
- **On the server**: each instance is an area of its own (§10), loaded while a player is
  in it; the players in it are sent its state, not the shared cell's (§21.4: by what
  their body sees). An instance's references get FormIDs of the server's own range so
  two copies of one cell never clash.
- **Kept**: a house's and a base's state in the database (§16: a table of instances by
  owner and cell, its references and items as rows), written as it changes; a dungeon's
  only while it lasts.
- **Clans**: a new entity of the server: a name, members with ranks, a base, a shared
  storage. Made and run in game (a clan menu) and by the admin connection (§15). They
  need accounts (A1).
- **Content**: which cells are houses, bases and dungeons, and how a house is bought or a
  base claimed, come from the server's content: its plugins and `server.toml` (§15),
  edited in the in-game editor's server layer (T1).

Phase I (instances) needs P7's database and server inventories, P4's interest and P8's
areas; clans need A1. Its done-when: two players each enter their own house through the
same door and see their own furniture; a clan's members share their base's storage; a
group's dungeon is cleared and made anew after it is left.

## 23. Parties: shared XP, group quests

The owner, 2026-11-27: "players in one party share XP, can take group quests and so on".
[design] A **party** is a server entity: a few players (a cap in `server.toml`, 6 by
default) with a leader, made by invitation and left at will; it lasts while it has
members, across their logins (kept in the database, §16). Not a clan (§22): a party is
for playing together now, a clan for belonging.

Built so far (§26.84, 2026-12-10): the parties themselves, a kill's XP split between the
members near it, the ping and the maps for the party alone, and what scripts ask. Not yet:
parties kept across log-ins, group quests, the HUD and the party chat.

- **Shared XP.** A kill's XP goes to every member within a distance of the kill (a
  setting, 5000 units by default), each its own share (co-op's kill credit, `coop_kills`,
  already shares a kill's XP among the players fighting it: a party's members share it
  whether they fought or not, while near). A quest's XP for one member (a personal
  quest's reward, `PlayerChange`) is its own.
- **Group quests.** A quest the server's quest list names `group` has one copy per party,
  as a personal quest has one per player (§6.2, `fnv_game::personal`): any member's
  conversation, activation or kill moves the party's copy; its scripts run with the
  member as the subject and the party as the owner of the copy; its rewards go to every
  member (to each its own game, `PlayerChange`). A player with no party has a party of one.
  Leaving a party mid-quest leaves the quest with the party.
- **With instances**: a dungeon (§22) is made for a party, and its members enter the same
  copy.
- **Seen together**: members see each other on the map and the compass wherever they are,
  each other's health on the HUD, and have a party chat.
- **For scripts** (§8): `GetPartyCount ref`, `GetNthPartyMember ref n`, `IsInSameParty a b`,
  `RewardParty ref xp caps [item count]`, and events for a member joining or leaving.
- **In code**: `fnv_game::personal`'s copies are keyed by an owner, a player or a party,
  instead of a player alone; `with_subject` puts the subject's party's group copies in
  beside its personal ones.

Phase PA (parties) needs P5b (done) and P7's database; with accounts (A1) a party is kept
by characters. Its done-when: two players in a party share a kill's XP at a distance; a
group quest taken by one moves on for both when the other finishes a step; each gets the
reward; a third player outside the party has none of it.


### 26.34 Segmented health bars, and name tags not through walls (2026-12-06)

The owner's ask of 2026-12-06: the other players' names and bars must not show through
walls; a player's bar shows only after this player struck it, as an NPC's does; and the
bars (players' and NPCs') were "murky": segmented bars as in the owner's picture instead.

- **Not through walls** (`nvf_play::world_marks::overhead_health`): every quarter second
  a ray from this player's eye to each other player's head top against the static
  collision (no actors, nothing dynamic; the same test the NPCs' bars use since 26.5,
  24 units of slack). Only the players seen get a name tag; the set is logged when it
  changes (`world marks: name tags: N player(s) in sight, behind walls: [...]`).
- **A player's bar after a hit**: the combat's struck list (`HitFeedback::struck`) already
  holds the puppets this player hits (their hit goes to the server, the puppet is struck
  here all the same); a player's bar is drawn while it is in the 20-second list the NPCs'
  bars use (`BAR_AFTER_HIT`). The name alone otherwise.
- **Segmented bars** [design: the owner's picture]: 30 upright segments, 3 units wide with
  a gap of about a unit, on a dark plate; lit for the health left (rounded up, a live one
  shows one), the rest dim; the top third of a lit segment a shade darker, its bottom
  pixel row lighter. Laid out in whole physical pixels (`BarPx`), the mark's root snapped
  to a pixel and the bar not scaled after layout (the distance fade's shrink now scales
  the words only, the bar's pixel sizes are worked out for it), and at full strength but
  for the distance fade (the dimming away from the crosshair stays on the words). The
  colours stay: the HUD's amber for players, the foe red for NPCs.
- **Checked (2026-12-06)**, one `release-quick` build, a server and two windowed clients
  (Alpha, Bravo) by the ranch house at Goodsprings (NVRanchHouse03, Alpha on the rock to
  its north, Bravo moved by `NVF_PLAY_TEST_GOTO` south of it, then between, then south
  again; Alpha shooting with `aimactor`/`aimnpc`). Both games logged the same changes:
  `name tags: 0 player(s) in sight, behind walls: [Bravo]` (Bravo's: `[Alpha]`) with the
  house between, `1 player(s) in sight, behind walls: []` once Bravo stood in the open,
  and behind the wall again when he went back; no tag drawn behind the house. Before
  Alpha's hits Bravo had his name alone; after two hits (13 each, `the host gets this
  game's hit on 0xFE00C001`, Bravo's game: `struck 00000014`) the amber bar showed under
  it, 27 of 30 segments lit, pixel-sharp. A Goodsprings settler had no mark before the
  hit and the red segmented bar with `Lvl.1 Goodsprings Settler` after it. On a rock's
  edge (the first try) a player half hidden can switch between seen and hidden every
  quarter second (the ray grazes the edge): the tag blinks there. The owner looked at
  both bars and approved them. The engine test suite was skipped at the owner's request;
  clippy (`-p nvf-play -p nvforever`) clean, `world_marks` unit tests 8/8.
- **After the look (2026-12-06)**, the owner: the words over an NPC's bar smaller, and a
  bigger gap between any bar and the words over it. The words over an NPC's bar are drawn
  at 0.8 of the tags' size (`NPC_WORDS`, a scale of the words' node with the distance
  fade's: the marks draw the game's font 3, `plain_font` is only its stand-in, and the
  game has no smaller cut of it), and the words start 6 units over the bar's plate
  (`WORD_GAP`); the box kept clear of the HUD (`mark_box`) the same.

### 26.35 Merchants kept by the server, and their presets (2026-12-06)

The owner's ask of 2026-12-06: merchants synced between players, and trade presets for
them. Before it the server already made every barter (P6, `online::trade`): the goods and
caps moved in the merchant's container on the server's world, but each player's menu
listed its own game's roll of the goods, and the price was only bounded (0.5 to 1.25 of
the items' value), so a player's game could ask for more caps than the game's prices give
(the "infinite caps" hole of the trust audit, item 6). [design]:

- **One stock for every player.** A client's barter menu opening tells the server
  (`repl::Trade::Open`: merchant and goods' container); the server watches that container
  for it as a shared container's (`online::stash`, `Stashes::watch`) and sends the goods
  and caps it holds, again whenever they change (another player's barter, a restock):
  the menu lists the server's, nothing of its own game's roll (emptied at the opening, a
  merchant that carries its goods keeping what it wears). A good another player bought
  while the menu was open leaves the list with a corner line ("... was bought by another
  player"; the caps' come and go untold). A restock is told as one line, "<merchant>
  restocked" (the server sends `Trade::Restocked` to the watchers before the new view),
  not as every good that went. The menu's own moves are the answer to its trade
  (`Done`), never a container `Take` or `Put`. Closing sends `Stash::Close`.
- **The server's prices.** With the goods the server sends its prices for that player
  (`Trade::Prices`: buying and selling per unit of value): the game's formula
  (`fBarterBuyBase` and the rest, barter-menu.md §4) at the Barter skill of the player's
  character on the server (`characters::as_character`), times the merchant's multipliers
  in the vendors file; selling never fetches more than buying costs, whatever the file
  says, so no multiplier makes caps out of nothing. The menu takes them in place of its
  own (`Trade::mult_set`), and online the player's own price tweaks (things worth nothing
  priced, prices by kind) are off. A barter is made only when the caps paid are at most
  what the items sold fetch at full condition with every mod they can carry, less what
  the items bought cost at the lowest condition the merchant holds them at, each line
  rounded as the menu rounds it, plus a cap for the sum's rounding (`trade::most_paid`);
  else "That is not the merchant's price", audited `refused`. This replaces the old bound.
- **Presets** (server.toml's `vendors`, `--vendors <file>`, the template
  `tools/online/vendors.toml`, `online::server::vendors`): a `[name]` block a rule:
  `merchant` (a placed merchant, an NPC base for every merchant of it, or the merchant
  container; `[default]` names none and is for every merchant no rule names), `goods`
  (loot presets of the loot file, §26.33, rolled in at each restock), `keep` (yes: beside
  the game's own goods, the container rolled anew from its base; no: the presets only),
  `caps` (a number or a-b after each restock), `restock` (real minutes; 0: the game's own,
  twice a game week) and `buy`/`sell` multipliers. A rule with goods or caps restocks once
  at the server's start (after the database's containers are put back), so its goods are
  there from the first barter. A merchant the server restocks on its own clock has its
  container's Respawns flag taken off on the server, so the game's restock never changes
  it unseen; each restock is sent to every player watching and kept in the database
  (`Stashes::touched`), and audited `restock`. A merchant whose goods are on itself (no
  merchant container) is not restocked. An error in the file (an unknown key, a preset
  not in the loot file) stops the server with its line. Commands: `vendors`, `restock
  <rule>|all`. The template sets `[default] restock = 120` and leaves the prices as the
  game's; two goods presets (`vendor-ammo`, `vendor-meds`) are added to the loot template.
- Protocol 175. Left: an item's condition and mods in the view (the menu lists the
  server's goods whole, the server checks against the lowest condition), a script's
  `ShowBarterMenu` discount and SetBarterPriceMult (they run in the player's game; the
  server's prices win: the menu's script multipliers are not taken online), the menu's
  goods before the server's arrive (a moment's empty list).
- **Checked (2026-12-06)**, `release-quick` 796e88d, a server with a vendors file
  (`[default] restock = 2`; `[chet]`: GSChet, goods vendor-ammo and vendor-meds, keep,
  500 caps, restock 1, buy 1.5, sell 0.5) and two windowed clients (Alpha, Bravo) starting
  at Chet in his store (first-join point GSChetREF). The loot template's
  `AmmoShotgun20Ga` is no record of FalloutNV.esm: now `Ammo20Ga`. Server: `vendor: 86
  merchants under the vendors file's 2 rules`, `vendor: Chet restocked (chet): 38 stacks,
  500 caps (...)`, `vendors` lists both rules, `restock chet` restocks him. Both clients:
  `stash: barter with Chet: its goods are the server's`, `trade: the server's prices with
  0x00104C79 ...: buying 2.210, selling 0.263`, `stash: Chet Inventory as the server has
  it: 37 stacks`; server `trade: Alpha opened barter with Chet ...: buying 2.210, selling
  0.263`. Alpha sold a 9mm Pistol (26) for a .223 Round (2): `trade: Alpha traded with
  Chet ...: 24 caps (at most 131)`; Bravo's open menu showed it (`.223 Round was bought by
  another player`, caps 500 to 476). Bravo with `NVF_PLAY_TEST_BARTER_OVERASK=200` asked
  224: refused, "That is not the merchant's price". A restock while both menus were open:
  `stash: Chet restocked` and the new list. The first run found two faults, fixed in
  796e88d: the menu's script multipliers replaced the server's prices every frame (the
  pistol sold for 52), and a restock was told as dozens of goods "bought by another
  player". The bound is loose for a weapon sold: every mod it can carry counts (131 caps
  for a pistol the menu prices at 26), since the server does not see its mods. The engine
  test suite was skipped at the owner's request; clippy (`-p nvforever -p nvf-play -p
  nvf-coop`) clean.

### 26.36 NPCs' strength: health and damage multipliers (2026-12-06)

The owner asked (2026-12-06) for stronger NPCs on the server. The game's difficulty does
nothing there: its damage settings scale the hits taken and dealt by `PLAYER_REF`
(`fnv_game::difficulty`, `Game::damage_mult`), and a server has no player of its own
(§20), so online play was always at Normal's ×1 [observed: code]. Two server settings
stand in for it.

- **Settings**: `npc-health` and `npc-damage` (server.toml, `--npc-health`,
  `--npc-damage`), numbers kept within 0.1 to 10, 1 by default. NVForever's Very Hard
  takes `fDiffMultHPByPCVH` 0.5 and `fDiffMultHPToPCVH` 2.0 when the load order lacks
  them (`difficulty::BY_PC`, `TO_PC`) [hypothesis: those defaults, spec difficulty.md
  §3.6], which is about `npc-health = 2`, `npc-damage = 2` here [design: a player's hit at
  ×0.5 kills an NPC as late as one at ×1 on twice its Health; the limbs' pools follow the
  bigger Health alike].
- **npc-health** (`Game::npc_health_mult`): `Game::max_health` of every actor that is not
  a player's (the player, a stand-in) nor a teammate is times it, so an NPC or creature
  loaded, spawned or respawned has the bigger Health from the start, and its limb pools
  (a share of the full Health) with it. Changed while the server runs, every NPC's health
  damage is scaled by new / old (`Game::set_npc_health_mult`), so each keeps its share of
  health. The guests' bars follow by themselves: the server sends an NPC's health as a
  percent of `max_health` (`world::share_npcs`, `NpcState::health`). [design] A Health a
  script set with SetActorValue is not scaled (it bypasses `max_health`).
- **npc-damage** (`Game::npc_damage_mult`, `Game::npc_damage_to`): an NPC's or a
  creature's hit on a player reaches the server as a hit on the stand-in
  (`CombatStats::coop_hits`, far fights too); after the server's armour step its damage
  and its limb damage are times it (`online::stand_ins`), the stand-in takes that and the
  player's game is sent the same (`RelayedHit::taken`). The effects the server's game
  applies to a stand-in (poisons, burns) go through `Game::damage_mult`, which asks
  `npc_damage_to` too. Not scaled: another player's hit, a player's companion's, a fall
  (`authority`'s falls), an explosion with no owner, a player's hit on an NPC. No change
  to the protocol.
- **Command** (console and the window's command line, in `help`): `npc` prints both;
  `npc health <x>` and `npc damage <x>` change one now (clamped); the server's game takes
  the new values on its next frame (`online::sync_npc_strength`) and logs
  `npc strength: ...`.
- Not yet [design]: an NPC hurt in a snapshot taken at another `npc-health` comes back
  with its damage as it was saved (a snapshot loaded before the server's game took the
  multiplier has its damage scaled once more).
- **Checked** [observed 2026-12-06, one `release-quick` build]: clippy (`-D warnings`) of
  nvforever (engine workspace) and fnv-game (root workspace; one `collapsible_if` in
  `object_respawn.rs` was there before and is not this change's); the tests were written
  (`server_config`, `coop_kills::a_servers_npc_multipliers_scale_npcs_only`) and not run
  (the owner's wish). A server with a copy of the test server.toml (`npc-health = 2`,
  `npc-damage = 2`) and netbots, driven by `NVF_SERVER_TEST_COMMANDS`: `server: NPCs'
  health x2, NPCs' damage to players x2`, `npc strength: NPCs' health x1 -> x2`. Three
  Giant Rats spawned at each bot: `npc strength: 0xFF000004's hit on 0xFF000000 x2: 15.9
  -> 31.9`, `co-op: 0xFF000004 hit player 2 for 31.9`; after `npc damage 1` the same rats
  `hit player 2 for 15.9`, with no `npc strength` line. Chet (GSChetREF) at ×2:
  `GetBaseAV Health >> 130`; `DamageAV Health 20`, then `GetAV Health >> 110`; after
  `npc health 1`: `>> 65` and `>> 55` (the same share); `npc health 2` again: 130 and 110.
  Not seen live: a headless client's bars (they read the server's percent, unchanged) and
  a poison's damage (it goes through `damage_mult`, the unit test's path).

### 26.37 PvP hits: blasts, weapon mods, power and sneak attacks, loaded ammunition; the Stealth Boy seen by others (2026-12-06)

The owner asked (2026-12-06) to close §26.22's open points and to sync the Stealth Boy's
look: another player under its field is drawn as the game draws a cloaked actor.

- **Blasts** [design]: a blast's hit carries where it went off (`RelayedHit::blast_at`,
  three floats at the end of the hit, protocol 176). The server refuses it when no place
  is told; when the target was farther than 1.5 × its explosion's radius + 96 units;
  when its own collision walls the point off from every place of the target (the ray
  nudged 24 units off the surface it went off on); and, for a shot (not a throw or a
  mine), when the point is walled off from the shooter's eyes over its last 4 s.
- **Weapon mods**: a new intent `intent::MODS` (5) tells the mods of the weapon in hand
  when they change or a modded unit is put on. The server puts them on its stand-in's
  unit: a mod put on is paid with its item (held: taken off at once, its later spend not
  taken again; or spent lately while modding a weapon not in hand), one taken off comes
  back (`holdings::apply_mods`). The damage is reckoned with the modded figures, and the
  slack is ×1.25 + 3 instead of ×1.5 [design].
- **Power attacks** [design]: taken when the player's newest attack (from its states,
  `Hits::observe`) is a power attack begun within 2.5 s, power swings at least 0.8 s
  apart, one hit per target per swing, its hits within 1 s of each other; otherwise the
  hit lands without the power multiplier (logged `power attack refused`).
- **Sneak attacks** [design]: sneaking at least 0.5 s, the target not fighting the player
  in the last 10 s, an NPC target not detecting it by the server's detection, a player
  target not facing it (60° half-angle, 3000 units, not walled off) unless the shooter is
  cloaked; otherwise no sneak multiplier and no free critical (`sneak attack refused`).
- **Loaded ammunition**: the kind spent last, unless a reload came after those shots
  (then the most held of the kinds, as before).
- **Stealth Boy**: the server marks a player cloaked while its stand-in's Chameleon is 1
  or more (the use told is applied by the game's rules there; it ends with the effect or
  death), logs `stealth: player N (name) cloaked / seen again`, and the states it passes
  on carry `more_flag::CLOAKED` (32) by its word (`Session::set_cloaked`). A client draws
  that player's puppet see-through with the refracting look of `stealth_field`
  (`ForceCloak`) and shows no name or bar over it.
- Test aid: `NVF_COOP_TEST_FORGE` `blast:<ref>:<damage>:<x>:<y>:<z>` and
  `pose:<sneak|power|sneak+power|none>`. Protocol 176: server and clients must update.
- **Checked** [observed 2026-12-06]: clippy (`-D warnings`) of nvf-coop, nvf-play and
  nvforever (engine workspace; `crates/` unchanged); unit tests (`release-quick`):
  nvf-coop 61 passed, nvforever's `online::server::hits`, `holdings`, `checks` and
  `online::wire` 20 passed. The engine test suite not run (the owner's wish). A live
  run (release-quick, a server with FalloutNV.esm only and a copy of the test server.toml,
  a headless client starting beside Chet in the General Store): `blast:` with a Frag
  Grenade on Chet (0x00104C79) at nine points round the player, two taken (`co-op: player
  2 (0xFF000000) hit 0x00104C79 for 20.0`), seven refused `hits: player 2 (tester)'s hit
  refused (7 so far): blast of WeapGrenadeFrag on 0x00104C79: a wall between the blast and
  it`. A Stealth Boy given by the server and used on the stand-in (`run on 1
  player.EquipItem StealthBoy`): `stealth: player 2 (tester) cloaked (Chameleon 75 on its
  stand-in)`, the puppet `cloaked: drawn see-through`, and 120 s later `stealth: player 2
  (tester) seen again (Chameleon 0 on its stand-in)`, `no longer cloaked`. Not seen live:
  the power and sneak attacks' refusals (the forged machete hits were refused first by
  `authority`'s reach, Chet being 520 units off, and `run ... player.MoveTo` does not move
  a player's game; the unit tests cover them), a weapon's mods told, a second client
  drawing the cloaked one.
- **Not yet**: the target's perks on the critical chance; a cloaked player is still seen
  by the NPCs of a client's own world only as the server decides; weapon mods made before
  this build are not on the server's stand-ins until taken off and put on again or the
  weapon re-equipped.

### 26.38 No name tag while sneaking, and a shorter name-tag range (2026-12-06)

The owner: a player's name tag (and the bar over it) must not show to the others while it
sneaks, and the players' name tags must be seen from much less far.

- **Sneaking**: no change to the wire. A player's state already carries `flag::SNEAKING`
  (its game's sneak control, `online::send`), which the server passes on and the
  others' games already read (their puppets crouch, `force_sneak`). The state now also
  fills `nvf_play::coop_social::Mate::sneaking`, and `world_marks::overhead_health` leaves
  a sneaking player out of the players in sight, so it gets neither tag nor bar; the
  line it logs names them (`world marks: name tags: N player(s) in sight, behind walls:
  [...], sneaking: [...]`). Standing up shows the tag again at the next quarter-second
  read.
- **Range**: the tags were in full to the setting `name-tag-near` (1500 units by
  default) and gone at `name-tag-far` (4000 units, about 57 m). On a server they are now
  gone at its `nametag-range` at most (`--nametag-range`, 100 to 16000 game units,
  default **1350**, about 19 m, a third of 4000 [design: the owner's "much smaller"]);
  the fade starts 500 units short of it (850 by default), or at the player's own
  setting when that is nearer; a player's own setting that is shorter stays
  (`world_marks::mate_tag_range`, `ServerTagRange`). Off a server the settings alone, as
  before. The NPCs' bars keep the player's settings.
- **Told to each player** (`online::standing`): with the Hardcore mode and godmode, when
  the player's stream starts, as a new effect record `repl::Effect::TagRange { units }`
  (record 13) **in an item of its own**: a game before this one drops an effects item
  with a record it does not know, so it drops only this one and keeps its old range; no
  protocol bump. Logged on both sides (`server: the players' name tags are seen out to N
  units`; the player's game: `standing: the other players' name tags are seen out to N
  units at most (the server's word)`).
- `server.toml` (`tools/online/server.toml`, `[world]`): `nametag-range = 1350`.
- The test aid `NVF_PLAY_TEST_MARKS_LOG` now ends each player's line with its distance,
  the range and whether its tag is drawn (`shown`, `hidden: sneaking`, `hidden: out of
  range`, `hidden: behind a wall`).
- **Checked (2026-12-06)**, one `release-quick` build of `online/test-nametag` (this step
  merged into `online/npc-strength-0`), a server with `nametag-range = 1350` and two
  windowed clients by the Goodsprings ranch house: Alpha on the rock at (-70618, -500)
  looking south, Bravo put 400, then 1130, then 2200 units in front of it, sneaking from
  40 s to 50 s (`NVF_PLAY_TEST_CONTROL` `sneak`). Alpha's game logged the server's range
  (`standing: ... seen out to 1350 units at most`) and, with `NVF_PLAY_TEST_MARKS_LOG`:
  400 units `shown`; crouched `hidden: sneaking` (`name tags: 0 player(s) in sight, ...,
  sneaking: [Bravo]`), its frame shows the crouched Bravo without a tag; standing up again
  `shown` (tag back in the frame); 1130 units `shown`; 2200 units `hidden: out of range`
  (with the old 4000 it would have been drawn). Clippy (`-p nvf-coop -p nvf-play -p
  nvforever`) clean; the engine test suite was skipped at the owner's request. Test build
  and `NVForever-online-test-7ab9deaf4.zip`.

### 26.39 Players' armour on the server: what is worn, and its wear (2026-12-06)

The owner asked whether armour works right online. A read of the code found two faults in
the server's armour step on a player's stand-in (§25 stage 2); the formula itself (DT,
then DR, the floor, the cap, the ammunition's DT and DR changes, the perks) is the
single-player game's and was right.

- **Worn armour, not carried armour.** The stand-in, placed from the player's base, was
  never outfitted, so `World::equipment` gave it an NPC's choice: the armour of the
  highest DT in each slot out of everything it carried. Armour in the pack protected as if
  worn, and a player wearing nothing kept the DT of what it carried (the old #1364 again,
  for stand-ins). The stand-in is now outfitted when it is placed, so its equipped items
  (the player's EQUIP and UNEQUIP intents, the stored rows' flags) are what it wears; an
  AddItem on it no longer makes it review and equip the best it has
  (`functions::items::review_equipment`) [design]. Fixed again after build fd42783e7 (the
  owner's logs: carried armour still gave DT and wore): each character put on the
  stand-in (`coop::CoopPlayer::put_on_actor`) replaced it with the player's own state,
  which is not outfitted; an actor other than the player now stays outfitted there.
- **Wear.** Armour wore only on `PLAYER_REF`: a hit on a stand-in wore nothing, and the
  player's game, which takes such a hit as it is (`RelayedHit::taken`), wore nothing
  either, so armour never lost condition online. The server now wears the stand-in's worn
  armour by each hit it sends on (after the duel and friendly-fire drops), by the hit's
  damage before armour (without `npc-damage`'s multiplier for an NPC's, §26.36: the
  owner's decision 2026-12-06, wear as in the single-player game), in the zone of its
  location (an explosion all of it, the head parts the head), by the game's own rule
  (`combat::wear_worn_armor`, `zone_at`); a godmode player's armour keeps its condition.
  The hit sent on carries that damage (wire kind 3, protocol 177), and the player's game
  wears its own armour by the same rule, so the two stay together; its WEAR intents are
  then no fall, or a rounding one. The server's condition is the one that counts in its
  armour step and is kept with the character.
- **Limb damage through armour** (the owner's PvP play, 2026-12-06: the torso took 10.7
  with Combat Armor or without): a player's hit reckons its limb damage on a puppet with
  no armour, and the server's armour step took off only its health damage. The limb's
  damage is the health damage dealt times the weapon's Limb Dmg Mult (the game's rule), so
  the server now scales it by the health damage after its armour step over the hit's
  before it (`stand_ins`; logged `limb damage on ... through its armour: a -> b`); an
  NPC's hit, reckoned the same way, comes about unchanged [design].
- **A dropped item keeps its condition and mods on the server**: a player's drop made a
  new reference at full condition, and the item picked up again came back so, while the
  player's game kept its own (Combat Armor at 84 % in the player's game, 100 % on the
  server). The units taken off the stand-in for a drop now give the reference their
  condition and mods (`characters::Units::To`), and a picked-up reference's condition and
  mods go back with it (`Units::With`), as the game's own drop does (`World::drop_item`).
  No wire change: which unit of several of one item a player dropped is not told, so the
  server takes the first of its stand-in's.
- Protocol 177: server and clients must update. (Written as 26.38 on its branch
  `online/armor-fix-0`; renumbered at the merge, §26.40.)

### 26.40 Everything merged into online/p1-server; one test build (2026-12-06)

The owner asked (2026-12-06) for the online branches to be merged and one test build made
with all the current work. `online/p1-server` (last 51c16f9b4, §26.27) now holds, each
step on top of the one before (every branch was built on the previous one, so the merge
was a fast-forward of `online/p1-server` to the combined branch): `online/world-respawn-0`
(§26.28, §26.29), `online/levelup-notice-0` (§26.30), `online/world-checks-0` (§26.31),
`online/hp-bars-0` (§26.34), `online/dungeon-event-0` (§26.32, §26.33),
`online/trade-sync-0` (§26.35),
`online/npc-strength-0` (§26.36), `online/pvp-stealth-1` (§26.37),
`online/nametag-sneak-0` (via `online/test-nametag`, its final 7ab9deaf4 and the note
a27b71168; §26.38) and `online/armor-fix-0` (§26.39). Not merged: `online/server-lean-0`
(work in progress, superseded by `server-lean-1`, already in) and the `online/test-*`
combined branches (their steps are in).

- **Conflicts** (only between the name tags and the Stealth Boy, which both grew from
  `online/hp-bars-0`): `nvf_play::coop_social::Mate` carries both `cloaked` (§26.37) and
  `sneaking` (§26.38); the name-tag filter in `world_marks::draw` leaves out cloaked
  players and draws the others out to the server's range; this file had both sections as
  26.38, the armour's is §26.39 now (its code comments still say §26.38, its number on
  its branch).
- **Protocol 177** (the armour's hit, §26.39): each step bumped it on the one before
  (174 → 175 trade → 176 PvP → 177 armour; the name tags made no bump), so no number was
  used twice. Server and clients must update.
- `python tools/smoke verify`: 1890 scenarios, fine.
- **Checked** [observed 2026-12-06]: clippy (`-D warnings`) of nvf-coop, nvf-play and
  nvforever clean; of fnv-game, one `collapsible_if` in `object_respawn.rs` that was there
  before (§26.36). The engine test suite not run (the owner's wish). One `release-quick`
  build (code as a83a2228e). A server with a copy of the test server.toml (FalloutNV.esm
  only, `npc-damage = 2`), 2 netbots, `NVF_SERVER_TEST_COMMANDS`: NetBot1 given Combat
  Armor, not put on; NetBot2 given Leather Armor (DT 6.0 in its DNAM) and
  `player.EquipItem ArmorLeather` on its stand-in; three geckos at each. NetBot1's hits all
  `DT 0.0` (454), NetBot2's `DT 6.0` at first, `combat: 0xFF000001's Leather Armor (Body
  hit) loses 21.8: condition 99.9% -> 85.4%` and so on down to 0 %, then `DT 3.0`.
  NVF-STATUS each second, both bots listed by `players`, no panic, a clean stop after
  400 s. Seen: a gecko's hit at ×2 wears 14.5 % of Leather Armor's condition (the wear
  goes by the ×2 damage, as designed); at 0 % the wear line is logged again for each hit
  (`0.0% -> 0.0%`) and the armour is not called broken (the single-player rule's path,
  unchanged). Not seen live: a player's own game wearing its armour by kind 3 (no real
  client in this run), godmode keeping it.

### 26.41 Weapon mods seen by the others, and kept through a drop (2026-12-06)

The owner's report on build a83a2228e: mods put on a weapon did not show on it, and were
gone after it was dropped; the items had come from the GM window. The GM window is not
the cause (its items are plain units on the stand-in, as any). What the logs of that run
showed [observed: the owner's client and server logs, 2026-12-06 21:21-21:26]: the
player's own game drew the modded models (`player weapon: mods 7 on`, the scoped,
silenced, extended Varmint Rifle) and the server took each mod (`has mods 7 now`), but:

- **The others drew no mods**: a player's state named its weapon and not its mods, and
  the puppet's equipment had mods 0. `PlayerState::weapon_mods` now carries them (the
  player's own word; only the look, the server's hits go by the stand-in's mods,
  `hits::mods_held`), and the puppet is drawn with them (`online::act`).
- **A dropped weapon lost its mods for the others**: the server's reference was plain
  (§26.39 now gives it the units' mods and condition), and a shared item
  (`repl::Value::Item`) carried no unit at all, so the others drew it plain and picked it
  up plain. `Value::Item` now carries the reference's mods and condition; a client gives
  its copy them (drawn modded, `nvf_play::dropped`; taken so).
- **Which unit was dropped**: with 123 Varmint Rifles and one modded, §26.39's server took
  the first unit, a plain one, and the modded one stayed on the stand-in. The drop
  (`repl::Loose::Dropped`) now tells its unit's mods and condition; the server takes units
  so modded first, the nearest in condition, then any (`characters::take_like`).
- **Mods spent twice**: a mod put on a weapon not in hand is told as spent first (a
  credit, §26.37) and as mods when the weapon is put in hand; the server took a held mod
  item before the credit, so the player paid twice (logged as the server's counts of the
  mod items, one lower, taken by the client). The credit now pays first.

Protocol 178: server and clients must update. Not done: a remote player's shots are not
heard silenced (the puppet's shot sound does not look at mods).

**Checked** [observed 2026-12-07, build b61579334 (with §26.39's outfitted stand-in fix),
release-quick]: clippy (`-D warnings`) of nvf-coop and nvforever clean, of fnv-game clean
but for the `collapsible_if` in `object_respawn.rs` (§26.40); the engine's tests not run
(the owner's wish). A server with 10 masters and two windowed clients (Alpha, Bravo:
`--join`, `NVF_COOP_TEST_SHEET`, `--data`, `NVF_REPORTS=0`), protocol 178 on both sides.
Run 1: the server gave Alpha a Varmint Rifle and its three mods; Alpha put it in hand and
modded it in the Pip-Boy (`NVF_PLAY_TEST_PIPBOY` `mod=`): the server "has mods 1 / 3 / 7
now", Bravo's puppet of Alpha redressed "weapon 0x0007EA24 (mods 7) now held"; Alpha's drop:
"Alpha's dropped 0x0007EA24 0xFF000002 keeps its condition Some(0.999) and mods 7", Bravo
"a player's dropped WeapNVVarmintRifle x1 0xFF000002 lies here too", drawn with
`varmintriflescopedsilencedext.nif`; Bravo picked it up (the copy's mods on Bravo's side not
logged). Run 2 (armour): Bravo's 9mm on Alpha in Leather Armor "DT 6.0 ... 7.0 dealt",
"loses 4.5: condition 99.9% -> 96.9%"; after Alpha's UnequipItem (the armour still carried)
"DT 0.0 ... 13.0 dealt"; Alpha dropped it ("keeps its condition Some(0.938)"), Bravo picked
it up and the server's row for Bravo's Leather Armor has condition 0.938. NVF-STATUS each
second, no panic.

### 26.42 Toward the Online architecture: the branches merged, a baseline, the coop names gone from the code (2026-12-07)

The owner's step-by-step move to the Online architecture: step 0 and stages 1 and 2 (stage 3
waits for the owner).

**Step 0, the branches.** `git branch --no-merged online/p1-server` named two `online/*`
branches. Merged: `online/test-levelup` (22df039a4; the players' test branch of world
respawn with the level-up notice, both already in p1-server, its note 26.30 patch-equal: the
merge changes no file). Not merged: `online/server-lean-0` (5c4a26c87, "wip"): the first
try of 26.21, replaced by `online/server-lean-1` (8fea42ee1), which p1-server holds; merged
it conflicts in `script.rs` and `npc_combat.rs` with what 26.21 kept.

**Stage 1, the baseline**: p1-server 22df039a4 (code = b61579334), protocol 178.

- The server as the test build runs it: `nvforever --play --server --no-messages
  --server-config server.toml` (or `nvf-server.exe server.toml`), the owner's server.toml: the
  10 masters, NewVegasAdditions.esm, OnlineDailySample.esp, Raiderbase.esp, abbunker.esp;
  port 47960, 150 players, 4 an address, 180 s to log in. The clients: `join.cmd` (`--data`
  the game's Data, `--play --join <server> --cell Goodsprings --plugins` the 10 masters
  and their `_lang` plugins), or the launcher.
- Private copies, outside the repository (never committed): the test folder's server
  database (copied with the server stopped, the database, its `-wal` and `-shm`, and a
  SQLite backup of it, `server-backup.sqlite3`: 3 accounts, 3 characters, 2109 items, 6564
  audit rows), the world save and its restore point, the host key, the players' tokens and
  known hosts, the settings files and start scripts: `Desktop\NVForever-online-baseline-22df039a4`.
- Smoke on the baseline (release-quick): online-server-start, online-netbots-join,
  online-gate, online-flood all PASS. Known failures before any change, not this work's:
  fnv-game's `player_ref_guard` (game.rs 37 against 36 in the list, the online actor tests
  7 against 4, the character 11 against 10) and two of tools/smoke's
  `test_death_recovery_isolation` (a launch through a `.cmd` recorder); the root clippy's
  `collapsible_if` in `object_respawn.rs` (26.40) is fixed (7be729925).
- Fixed bytes, a commit of their own before the rename (8fdd28eea): every sample message's
  packet (`net::fuzz::samples`, 54) against `nvf-net/src/net/golden-packets.txt`; a
  character as the database keeps it (`characters.state` JSON), a level-up choice, kill and
  hit credits read and written back the same (fnv-game `tests/online_serde_golden.rs`); the
  saves' other-players keys (fnv-save `other_players_keys_are_fixed`).
- What stage 2 must keep (the acceptance list): one account, one session at a time; items
  kept through moves (drops, pickups, trades, stashes); a player's messages for another
  refused; a game alone still plays.

**Stage 2, the rename** (f5b786f2b, one commit, no behaviour changed). The code's own coop
names became online/net names: the crate `nvf-net` (`nvf_net`, fuzz `nvf-net-fuzz`),
fnv-game `online::{character, rules, services, perks, kills}` (`OnlineCharacter`),
fnv-save `OnlinePlayerEntry` and `OnlinePlayerView`, nvf-play `online::{audio, companions,
downed, heads, progress, social, dialogue::{talk, subtitles}, minigames::{tables,
armwrestle, drink}}` and `poker::online`, `slots::online`, nvforever's resource
`OnlineState`; fields by what they mean (`Game::is_remote_client`, the menu's
`player_trade`, the doctors' `doctor_services`); the logs' `co-op:` is `online:` (the smoke
expectations renamed with them, none loosened), the screens' words "online".

Kept as they are until the step that moves the files and the wire (stage 9), because a
file, a save, the database, the network or the owner's scripts hold them:

- the saves' JSON key `coop` (game snapshot, save header, the engine's part: a serde rename
  on the renamed fields), `coop_map_head` (a character's kept map head);
- the packets' magic `NVCO`, every message's bytes (protocol 178);
- the files `coop-token.txt`, `coop-assets/`, the schema `fnv.coop.online-quests/1`;
- the test aids and switches `NVF_COOP_*`, `NVF_PLAY_TEST_DRINK_COOP`,
  `NVF_PLAY_TEST_ARMWRESTLE_COOP`, the photo aid's `open-coop`; the flag `--coop-base`;
  the command `fnvtool coop`; the ini key `PipBoyLiveInCoop`; the perks' IDs
  `NVFCoopHealingHands`, `NVFCoopQuackSurgeon`;
- the launcher's `nvforever-coop.exe`, its firewall rule "NVForever Co-Op", its home folders
  ("<name> Co-op", `coop`) and its page name `coop` in its settings;
- the documents `online-replication.md`, `online-save.md`, history (26.1-26.41, the archive) and
  scenario names (`photo-mode-coop-hold`, `slots-coop-*` in notes).

A `git grep -i coop` of the code (not vendor) now finds only those, the tests that check
the saved key, and `Cooper`/`cooperative` (the data's names, wgpu).

**Checked** [observed 2026-12-07, release-quick of f5b786f2b]: clippy (`-D warnings`) of
both workspaces clean; the fixed bytes unchanged (nvf-net `packets_are_the_recorded_bytes`,
fnv-game `online_serde_golden`, fnv-save `other_players_keys_are_fixed`, run by name; the
engine's other tests not run, the owner's wish); `python tools/smoke verify`. Smoke:
online-server-start, online-netbots-join, online-gate, online-flood PASS as on the
baseline. A run of photo-mode-coop-hold (single player, not run on the baseline) failed:
the test aid never opened photo mode; left unexamined, the owner wants no single-player
runs here. Live: a server on a copy of the test folder's database and world snapshot (the
owner's server.toml, port moved): "3 characters kept", the snapshot restored (3230 changed
references), "113 of 167 containers players changed are as the database keeps them"; three
netbots joined, registered, made characters and were let in; `save` wrote the world into
the database twice; NVF-STATUS every second, no panic.

### 26.43 Stage 3: the session owns a player's life on the server (2026-12-07)

The owner's stage 3 of the move to the Online architecture: no system may tell who a player
is, or what it may do, from the link's slot alone (a number the link gives the next player
as soon as the last one in it is gone). Protocol 178 and the saved data unchanged.

**What was found** (the inventory, before the change): the slot (`u8`) was the key of
everything the server knew of a player: the account logged in to (`accounts::logged`), and
from it the gate's log-in check, `roles::is_admin`/`is_god`, the GM window, the chat's
admin commands, `standing`, the netbot exemption; the character kept and its read
(`characters::Kept`: some 25 maps and lists by slot, `keeps` deciding movement), the gate's
buckets and its "let in" set, the stashes watched, the stakes, the plugins sent, the
replication stream's per-player state and the messages not yet read (`repl.inbox`,
`*_in`), and the database's answers under way (a log-in's `Pending`, a character's
`Lookup`) named only the slot. Each system let go of a slot by `retain(peers has it)` once
a frame. What that let through:

- **A slot reused in one frame** (a player leaves and a new one takes the lowest free slot,
  both in one frame's events: the link gives slots lowest first, so this is the usual case
  after a kick): `peers` held the slot again before any `retain` ran, so the new player
  inherited the old one's log-in (its account, so its admin and godmode), its character, its
  stashes and stakes, and the gate's "let in" entry, which then kept the new player from
  ever being let in at the link.
- **A log-in's answer after its player left**: the answer was taken for whoever was in the
  slot by then: a new player logged in to the old one's account without its password.
- **Two log-ins to one account at once**: "one session an account" looked only at the
  accounts already logged in, not at the checks under way: both passwords checked, both
  logged in.
- **A kick by slot**: the link's `kick(u8)` and every send to a slot went to whoever was in
  it on the link's thread, which may already be a new player the server's frame has not
  heard of (the link runs on its own thread).

**What was done** (`nvf_net::sessions`, `online::server::sessions`):

- **The identities, apart**: `ConnectionId` (the wire's slot), `SessionId` (the slot and
  the link's generation: `net::Session` numbers each new player it takes, `Event::Joined`
  carries it; a player back from a dropout by its token, from any address, keeps it),
  `AccountId` and `CharacterId` (the database's keys: the name, case ignored); the world
  object keeps its `FormId`.
- **One table, explicit phases** (`Sessions`): `Connected` → `Authenticated` (the log-in
  taken) → `CharacterLoaded` (read back or made: its movement is taken) → `Synchronizing`
  (let in at the link: the others hear it) → `Playing` (its first state after that), each
  only from the one before; beside them *lost* (the dropout, `Lost`/`Back`) and the end
  (`Closed`: left, the grace run out, kicked, replaced by a newer session in the slot), and
  *closing* (the server ended it, its end not yet heard: it is nobody, takes nothing, but
  keeps its account until its character is saved).
- **Every event through the table first** (`Sessions::hear` in `take_events`): a message is
  its slot's live session's or it is dropped (`gate: N message(s) dropped: their player's
  session is over`); the gate judges it by that session's phase and keeps its buckets by
  session.
- **One way out** (`sessions::release`): however a session ends, its stand-in goes, its
  character is handed to be saved (`characters::Kept::left` takes it whole) and every
  system's share is let go at once, before the next event: accounts, the gate, characters
  (`Kept::forget`), creation, checks, hits, needs, authority, prediction, chat, GM, plugins,
  standing, stashes, stakes, zones, deaths, campfires, replication (its messages not yet
  read too), areas, conversations, the cloak, doors and progress queued, table games.
- **The account held from the password's check** (`Sessions::reserve`, a `Ticket`): a second
  log-in to it meanwhile is refused ("that account is playing already"); the database's
  answer is taken only for that very session (`Sessions::authenticated`), else it is logged,
  audited (`log-in dropped`) and the account let go; a character's read is sent only while
  its session is live.
- **The server's kick** (`sessions::kick`, the `kick` command, the plugins' refusal, the time
  to log in): the session is closing at once, and the link drops that session only
  (`Link::kick_session`); **what goes to one player** goes only to the session the server
  knows (`Session::set_sessions`, set after each frame's events and at each kick: a reliable
  item, progress for one, a hit, a move's answer, actors, a name, the admission, a kick).
- **Roles by session**: `roles::is_admin`/`is_god` take a `SessionId` (an admin's account,
  while that session is live); the status line says each player's phase (`"session"`).

**The bugs it closes** (found by the inventory, closed by the mechanism itself, so in the same
commit as the change, bb4a789f4): the four above (a slot reused in one frame inheriting a
log-in, its admin, its character and the gate's admission; a late log-in answer logging the
next player in the slot in without a password; two log-ins to one account at once; a kick or
a send by slot reaching a newer player).

**Checked** (2026-12-07, release-quick build of 233329255):

- The six cases of the stage as tests of the link and the table (`nvf-net`, `net::tests`
  `sessions_*`): a slot reused in one frame is a new session that has nothing of the old
  one; one account, one log-in at a time (the second refused while the first's password is
  checked); a database answer after the player left is dropped and its account let go; a
  return by token from a new address is the same session; the grace run out closes it as
  expired; a kicked admin's slot goes to a stranger who is no admin. And what is meant for a
  session reaches only it. All 75 tests of `nvf-net` pass, the recorded bytes too
  (`packets_are_the_recorded_bytes`); `fnv-game` `online_serde_golden` (2) and `fnv-save`
  `other_players_keys_are_fixed` pass: protocol 178, the saved data as it was. The gate's,
  accounts' and roles' tests (19) pass.
- Smoke `online-server-start`, `online-netbots-join`, `online-gate`, `online-flood`: 4 PASS
  before (f5b786f2b, the same code as 4c2c1263c) and after.
- Live, a server on a copy of the database of the 22df039a4 baseline (port 47971, NetBot2 an
  admin): two netbots logged in (sessions 1, 2, playing; NetBot2 told it is a game master); a
  second NetBot1 at once refused ("another player has it, or is logging in to it"); `kick
  NetBot2` closed session 2 at once ("sent away: by the server's operator; was playing"); a
  netbot logged in to no account took the freed slot as session 4, was not told it is a game
  master, and its movement was dropped as before; NetBot2 back logged in to its account as a
  new session (6) and was a game master again by its account. A second run: NetBot1 gone
  without a goodbye was lost, and after the grace "closed: lost for too long"; NetBot1 back
  in the same slot as session 2 logged in and played. The status line's `"session"` showed
  `connected` and `playing`; no panic.

**Not checked live**: a return from another address (a netbot cannot change its address;
the test covers it); a character's saving at a kick (netbots send a sheet, never the full
copy a character is kept from, as before this stage: a real client is needed); the
plugins' refusal and the log-in timeout kicks through `sessions::kick` (same path as the
`kick` command).

**Left**: the systems' own per-player state is still keyed by the slot (`peers`, the
replication's, characters', the gate's dropped counts by display number); it is right only
because every session's share is released at its end before the next event. Keying it by
`SessionId` would be a stage of its own. The netbot prints "sheet was refused:" for a sheet
taken (its `why` empty); the gate's lines number players from 1, the others from the slot
(both before this stage).

### 26.44 Stage 4: a player's items change by the server's operations (2026-12-07)

The owner's stage 4 of the move to the Online architecture: the network handlers make
commands, and one path makes them: the authorized session, the current state checked, both
sides changed together, a result, then replication and the database.

**What was found** (the inventory, before the change). Every handler that changed who holds
what did it in independent steps: the world's side at once (`World::add_item`/`remove_item`
on a container, a merchant's goods, a pocket, a body), the player's side queued
(`characters::Kept::moved`, applied to the stand-in by `keep_characters` on a later frame,
or dropped), and the database apart (`Store::move_items` for a container, the character's
own rows only at its next save, a minute later, or nothing).

| handler | what it changed, in which steps | dupe / loss found |
| --- | --- | --- |
| `stash` Take/Put (shared containers, bodies) | container now; player queued; `move_items` | **a Put was not checked against what the player holds**: a client could put in a container what it never had (the stand-in's take found less and only warned): a dupe |
| `stash` Steal/Plant (pockets) | victim now (`remove_item`, any part of it); player queued | a partial take left the victim short and the player nothing; no serial check (a steal heard twice rolled and moved twice) |
| `trade` Barter (merchants, §26.35) | each line on its own: merchant's container line by line, player queued, `move_items` | **a form named twice was checked line by line**: two lines of 5 of an item held 5 times passed, the merchant got 10 and paid for 10: a dupe of items and caps; an error half way (`add_item`) left half of it made |
| `trade` Craft | player queued; audit | ingredients checked line by line (the data's recipe cannot repeat a form, so no dupe found) |
| `wagers` stakes and wins (players' trades are stakes into a pot, §26.6) | player queued; the book (`Ledger`) | a win took the stake out of the book before the player's side, which could then be dropped (no character known): the stake gone, nothing won |
| `replication` drops and pickups (§26.20, 26.41) | the reference placed/deleted now; player queued | a pickup by a player with no character known deleted the item for everyone and gave it to nobody: a loss |
| `life`: death (to the body), the starting kit, a respawn's kit | body now, player queued; kit queued | the body's items `remove_item` + `add_item` lost condition and mods; a failed add lost the item |
| `progress`: an event's reward | player queued | none beyond the queue's |
| `hits`: ammunition the server spends (§26.22) | player queued | none beyond the queue's |
| all of the above | the queue (`Kept::moves`) was let go with the session | **a move queued in the frame its player left was dropped**: a take's item gone from the container and never on the character (loss); a put's item in the container and still on the character it saved as it left (dupe) |

Not item moves, left as they were: an item used (`holdings`, a use intent: checked against the
stand-in and spent there, one side), GM give/spawn (`gm`, admins only, on the world), restocks
and loot presets (`vendors`, `loot`: the world's side only, kept as a container's rows).

**What was done.**

- `fnv_game::online::ops` (the pure rules, 6 unit tests): `normalize` (a command's lines as
  one total per form; a line of no form or a count at or below 0 refuses it all), `Plan`
  (each holder's items out and in, checked as a whole: every form an item, every holder
  there, a holder's whole outflow of a form against what it holds), `Journal` (results by
  command key, bounded).
- `online::server::ops`: `Command` (kind, who, the plan, the units, the key, the answer),
  `Holder` (`Player(slot)`: its character, `Kept::inventory_mut`; `Container(ref)`),
  `Ops::execute` (seen before → `Repeat`; checked → `Refused`; applied whole → `Done` with
  the groups taken; then the write), `Ops::poll` (each frame, `ops_server`: writes kept,
  answers sent, failed writes tried again). Units move with their condition and mods (a
  take's groups are what the give gets). The queue `Kept::moves` is gone: nothing changes
  a player's items later than its other side.
- Every handler of the table makes a command: stash Take/Put/Steal, barter, craft, stakes
  and wins (the player's side first, then the book), drops (placed, then the operation; a
  refusal takes the reference away again), pickups (the operation, then the reference
  deleted; refused, it stays), death to the body, kits, rewards. Hits' ammunition is taken
  off the stand-in at once (one side, kept with the character's save).

**Applied and saved** (`server::ops` module notes):

- *Applied*: the server's world holds it; later commands are checked against it; every
  player sees it. Container moves, drops, pickups, stakes and wins are applied when the
  player's game is answered (or not refused): its game made them already.
- *Saved*: the database committed the operation (`nvf_store::Store::commit`: the rows of
  every container and character it changed, as they are after it, and its line in
  `operations`, in one savepoint). A barter, a recipe and a steal that came off are
  answered (`Trade::Done`, `Stash::Stolen`) only once saved; the frame never waits (the
  store's thread, the answer polled).
- A failed write is tried again (1 s doubled up to 30 s) with the rows as the world holds
  them then, under the same key, until it is kept; a player whose session ended
  meanwhile is no longer written by it (its whole character was saved as it left), and its
  answer goes to nobody (not to a new player in its slot).

**Repeats**: a barter, a recipe and a steal carry the client's serial: the key is session,
kind and serial (a session back by its token keeps its id, stage 3), so the same command
heard again is answered with its first answer and never applied again; the database's key
is unique too. Container moves, drops and pickups carry no number, and need none: each is
checked against the state its first making changed (a take finds the item gone, a put
finds it no longer held, a pickup finds the reference taken); a win is paid only against a
stake still in the book.

**The protocol** is unchanged (178): no packet changed, the recorded bytes stand. **The
database** has schema 6: the table `operations` (`op` unique, `at`, `kind`, `who`,
`detail`), added at start by the usual migration with the file copied beside first
(`server.sqlite3.bak-<date>`). The world's save format is unchanged.

**Gifts wait for the character.** A new player's starting kit comes at its first spawn,
before its game sends the character it made (or the database's copy is read); the queue
used to wait for it. `give_player` now keeps such a gift (`Ops::waiting`) while the
player's character is not there and gives it, as one operation, in the frame it comes; a
session that ends first drops it (`Ops::forget`). Found in the live check below (the kit
was refused, "Player(1) is not here"); fixed in its own commit.

**Checked** (2026-12-08):

- The owner's six checks as tests in `server::ops` (a test world of inventories and a real
  `StoreThread` on a file; the world and the database's rows compared, not log lines):
  items that do not exist (a form that is no item, a holder not there, more than held)
  refused with nothing changed; repeated lines one total (2 lines of 2 Stimpaks from 2
  held refused whole, 2 lines of 1 taken as 2); two players take the last pistol (one has
  it, its condition kept; the other refused; one pistol in world and database); a command
  heard again (answered as the first, applied once); a player gone before its answer (the
  operation stands in world and database, its answer goes to nobody, not to a new player in
  its slot); a failed write (a trigger refuses it: the world has it, it is not told saved;
  the trigger gone, it is kept once, as the world is then). Also nvf-store's operation
  tests (both sides and the key once; a schema 5 file gains `operations` and keeps its
  characters; a failed operation keeps nothing and is kept when sent again).
- nvforever `online::` tests (140), nvf-store (16), nvf-net (75, with
  `packets_are_the_recorded_bytes` and the sessions'), fnv-game `online_serde_golden`,
  fnv-save `other_players_keys_are_fixed`; clippy `-D warnings` on the changed crates.
- Smoke: `online-server-start`, `online-netbots-join`, `online-gate`, `online-flood` PASS
  (as on stage 3's code); `tools/smoke verify` fine.
- Live, on a copy of the owner's database (schema 5, from the baseline folder; port 47971):
  the server migrated it to 6 with `server.sqlite3.bak-2026-12-07` beside it, its three
  characters kept. A netbot with a kept character (a copy of one, as `NetBot1`) worked a
  container placed beside it (`NVF_NETBOT_STASH`): put 10 caps, took 4, asked 1000 and got
  the 6 there (994 refused), put 5 Stimpaks, sent one take of 4 twice (both refused: the box
  had none). The database then held 4 `operations` rows, the character's caps 25 + 100 -
  10 + 4 + 6 = 125 and Stimpaks 93 - 5 = 88, the box 5 Stimpaks: as the world. Restarted,
  the server read the same rows (items and operations unchanged, the box among the
  containers "as the database keeps them"), and the character came back with them.

**Not checked**: a barter, a recipe, a steal, a stake, a drop, a pickup and a death with a
real client or a netbot (the netbot does not do them; the tests make their plans the same
way); a full disk on the owner's machine (a trigger stands in for it).

**Left** (stage 5 and later, the owner's call; the first three and the last done in §26.45):

- A loose item's world side (a drop's reference, a pickup's deletion) is kept by the world's
  snapshot (every 5 minutes), its character side at once: a crash in between can leave an
  item both on the ground and on the character, or on neither.
- Wagers' book (`Ledger`: stakes in a pot) lives in memory: a server stopped with a pot
  open gives its stakes back to nobody.
- An item used (`holdings` intents), a respawn's other parts, GM give/spawn, restocks and
  loot change one side directly, as before; hits' ammunition is taken off the stand-in at
  once, kept with the character's save.
- Stash Take/Put, drops and pickups carry no command number (the protocol stands): a
  repeat is safe by the state it finds, but not answered from the journal.
- Placed references' ids (`0xFF…`) can be given again after a world snapshot older than
  the database: the copy held rows of an earlier box under the id the new one got (the
  first write of an operation on it replaces them). Seen in the live check; was so before.
- `fnv-game`'s `a_character_goes_on_a_stand_in_and_comes_back` fails (`outfitted`), on
  stage 3's code as well; not touched here.

### 26.45 Stage 4, the rest: drops, pickups and stakes kept whole; the other changes as operations (2026-12-08)

The owner's three items left by §26.44 (branch `online/operations-1`).

**1. Drops and pickups** (`server::loose`, nvf-store's `loose`). A drop's reference is made,
then one operation takes the units off the character and keeps the reference's row (form,
count, condition and mods taken from the units dropped, cell, position, rotation, `lies` 1)
with the character's rows in one transaction. A pickup puts the units on the character and
takes the row away in one operation (a reference the plugins placed is kept as taken,
`lies` 0), then the reference goes from the world. A dropped item cleared after its time
(`dropped-minutes`), a taken item the respawn puts back and a dungeon made anew (its items
back, its drops cleared) take their rows away. At start, once, with the containers the
database keeps, the database is the truth of these references and the world's snapshot
only of where they lay since: a row lying is made to lie (its reference undeleted with the
row's count, condition and mods; or placed again under its number; or, that number another
reference's, under a new one, its row moved); a row taken is made gone; a player's drop
lying in the snapshot with no row was picked up after the snapshot and goes. A failed write
tried again keeps only the loose changes the world still bears out (`Holdings::lies`), so a
retry never puts back a row a later operation took. The first start of a database of
schema 6 keeps the snapshot's drops as rows (meta `loose-seeded`) instead of removing
them. Log: `loose: N rows kept: ...`.

**2. Stakes** (`wagers`' `Ledger`, nvf-store's `stakes`). Every stake, win and refund
changes the book's rows (one per stake: its id, character, form, count) in the same
operation as the character's items; a book change with no items (a house's pot settled)
is kept at the frame's end. **After a restart the stakes still up are given back, once**
(the owner's choice between restoring the pots and returning them: a pot's players, its
house limits and its rolls are not kept, so a restored pot could not be paid fairly): at
start, before any character is read, each stake's units go back on its character's rows,
an audit line "stake returned" (or "stake dropped" for a character no longer kept), and the
row goes, in one transaction; a crash during it leaves it all to the next start. A stake
partly paid is returned in proportion. A failed write tried again keeps only the book
changes that are still the latest for each stake.

**3. The other one-sided changes as operations.** An item used (`intent::USE`: aid, food,
a book) is checked against the stand-in, taken by the game's rules, then kept as an
operation (`Ops::keep`: the character's rows and the journal at once); an intents message
heard again (same session and number) is not taken again (`Ops::first`), so an item is not
used up twice nor its effect had twice. GM `give` (the command and the GM tools' spawn of
an item, `admin::gm_give`) goes through `give_player`, one operation; a merchant's restock
and an event's loot are kept as operations of the containers filled. **ApplyHit and
Respawn** go a thin path with no journal line (`Ops::begin`, `done`, `refuse`: a live
session first, the checks as before, the result counted); the combat numbers are unchanged.
The admin `spawn` (PlaceAtMe of an NPC or an item beside a player) stays a world change,
not a player's item.

**Also**: `fnv-game`'s `a_character_goes_on_a_stand_in_and_comes_back` expects the
`outfitted` mark §26.39 gives a character read back from its stand-in (the test, not the
code, was behind). Netbot aids `NVF_NETBOT_DROP=<n>` (5 s after the log-in) and
`NVF_NETBOT_PICKUP=1|0x<reference>`.

**The protocol** is unchanged (178): no packet changed, the recorded bytes stand. **The
database** has schema 7: tables `loose` (`ref` key, `lies`, `form`, `count`, `condition`,
`mods`, `cell`, position, rotation, `at`), `stakes` (`id` key, `character`, `form`, `count`,
`detail`, `at`) and `meta` (key, value), added at start with the file copied beside first
(`server.sqlite3.bak-<date>`). The world's save format is unchanged.

**Checked** (2026-12-08):

- Tests (`server::ops`, a test world and a real `StoreThread` on a file): a drop and a
  pickup survive a crash in one place (the world after the operation lost, the database
  read again: one item, on the ground or on the character, never both or neither); a stake
  up at a fall is given back once; an item used twice by one message is used once; a GM's
  give is kept at once; two players take the last item from a body (one has it); a command
  of no items needs its session. `server::loose`: what the database says lies; a first
  start keeps the snapshot's drops. nvf-store: loose rows go with their operation (and a
  schema 6 file migrates), stakes up are given back once. `wagers`: the book tells what to
  keep. nvforever `online::` (149), nvf-store (18), nvf-net (75, with
  `packets_are_the_recorded_bytes` and the sessions'), fnv-game
  `a_character_goes_on_a_stand_in_and_comes_back` and `online_serde_golden`, fnv-save
  `other_players_keys_are_fixed`; clippy `-D warnings` on the changed crates.
- Smoke: `online-server-start`, `online-netbots-join`, `online-gate`, `online-flood` PASS;
  `tools/smoke verify` fine.
- Live, on a copy of the owner's database (schema 5, from the baseline folder; port 47971),
  the server killed by its PID with no save after each step (the newest world snapshot a
  day old, so every start came from a world without the steps): migrated to 7 with
  `.bak-2026-12-08`, the snapshot's 2 drops kept as rows; NetBot1 (a copy of a character)
  dropped 10 caps (caps 25 to 15 and the row at once); killed, started: the drop placed
  again under its number, 15 caps; dropped 5 more; killed, started: both placed again;
  picked the 5 up (15 caps, the row gone at once); killed, started: the 5 nowhere in the
  world, 15 caps. A stake of 7 caps written into the database as if a pot was open: given
  back once at start (22 caps, "stake returned"), not again at the next start. GM `give
  NetBot1 Stimpak 3` (an operation, 93 to 96) and the stash steps as in §26.44 (put 10,
  take 4, take 6, 994 refused, 5 Stimpaks put, a take of 4 sent twice refused twice): the
  database held 22 caps and 91 Stimpaks, as the world. A pickup of a drop 3210 units away
  was refused (more than 600).

**Not checked** live: a real stake through a game's menus (the netbot does none; written
into the database instead), an item used, a restock, an event's loot, a hit and a respawn
with a real client (the tests and the smoke's netbots cover their paths).

**Left** (the owner's call):

- Stash Take/Put, drops and pickups carry no command number (the protocol stands): a repeat
  is safe by the state it finds, not answered from the journal.
- A container spawned after the newest world snapshot is not in the world after a crash,
  though the database keeps its rows (seen live: a toolbox spawned, "113 of 168 containers
  ... as the database keeps them"); placed references' numbers can be given again after a
  snapshot older than the database (§26.44). A drop's row brings its reference back; a
  placed container's does not yet.
- Hits' ammunition, spent/put on/taken off/worn down intents stay on the stand-in, kept with
  the character's save; the house's limits and a pot's rolls are not kept (stakes are
  returned, not restored).
- A drop restored when the snapshot lacks it is placed where it was dropped, not where it
  came to rest.

### 26.46 Command numbers for stashes, drops and pickups; the server's placed containers kept by the database (2026-12-08)

The two items §26.45 left (branch `online/operations-2`).

**1. A command's own number** (protocol 179). A container's take and put
(`repl::Stash::Take`, `Stash::Put`), a drop (`repl::Loose::Dropped`) and a pickup
(`Loose::Took`) carry `serial`, the first word after the item's tag: the client numbers
them from one count for its run (`replication::command_serial`), so a session back by its
token never repeats a number. The server keys each by session, kind (`stash`, `drop`,
`pickup`) and number, as a barter's and a steal's (§26.44): heard again, it is answered
from the journal with the first answer (`Ops::replay`: the same `Stash::Refused`, the same
`Loose::Made`, the same `Loose::Refused`, or nothing for one that came off whole) and
neither checked nor made again; every answer is kept as it is sent (`Ops::answered`), a
refusal before any operation (out of reach, locked, too far) too. What it fixes: a copy of
a take that came off was refused against the container it had emptied, and that refusal
made the player's game undo a move the server had made (the player lost the items in its
own game, the server kept them on its character); a copy of a drop placed a second
reference and took the units again. The server's side of a take or put is
`stash::stash_move` (on any `Holdings`, so tested without a world).

Changed on the wire: those four items only (`kind::STASH` tags 2 and 3, `kind::LOOSE` tags 0
and 2: a `u32` number inserted after the tag). `golden-packets.txt` was written again for
179: every line differs from 178 only in the header's version bytes (no sample message
carries these items; checked line by line); a test of `repl` fixes the four items' bytes.

**2. Containers the server makes, kept by the database** (`server::placed`, nvf-store
schema 8). A run-time reference (a number from 0xFF000000) whose base is a container (a
player's body, a box an admin placed, one a script placed) is kept as a row of `placed`
(number, base, cell, position, rotation) from its making to its going:

- Made: the frame's sweep (`placed::placed_server`, each frame the world's presence serial
  or its next number changed) keeps the row with the contents' rows in one transaction
  (`Store::set_placed`). An operation on its items keeps its row too, in the operation's
  own transaction (`Holdings::placed`, `Operation::placed`), so its contents are never kept
  without it. Gone (deleted): its row and its contents' rows go.
- Numbers: the database reserves the run-time numbers ahead of the world's next one (meta
  `next-ref`, moved 4096 ahead when half is used); at start the world numbers from above
  the mark and above every run-time number the database names (`Store::refs_from`: placed,
  loose, the containers' rows). A number is not given twice, whatever snapshot the world
  came from; a crash skips at most 4096 of 16 million.
- At start (`placed::restore`, before the containers' rows are put on the world): a row
  whose reference the world has stands (undeleted if the snapshot had it deleted); one the
  world lacks is placed again under its number, or, that number another reference's, under
  a new one with its rows moved; a run-time container of the snapshot with no row went
  after the snapshot and goes. The first start of a schema 7 database keeps the snapshot's
  as rows (meta `placed-seeded`). Log: `placed: N rows kept: ...; new run-time numbers
  from 0x...`.
- The containers' rows of a run-time number are put on the world only for a placed
  container kept, or (as before) for an actor of the snapshot's world; rows of a number no
  container has now are **kept in the database, not used, not deleted**, and counted at
  start: `stash: N containers' rows name a run-time number no container has now`.

**The protocol** is 179 (the four items above; every exe that talks on the network is
replaced). **The database** has schema 8: table `placed` (`ref` key, `form`, `cell`,
position, rotation, `at`), meta keys `next-ref` and `placed-seeded`, added at start with the
file copied beside first (`server.sqlite3.bak-<date>`). The world's save format is
unchanged; `fnv_sim::World::next_created` reads the next run-time number.

**Found in the live check and fixed** (a commit of its own): the pickup's operation was made
without its number and a pickup that came off sent no answer, so its copy was taken again,
found "taken already" and refused, and the player's game gave the item back. The drop's and
the pickup's operations are now keyed; an answer kept with no reason is recorded as done.

**Checked.** Clippy (nvf-net, nvf-store, nvforever; fnv-sim at the root). Tests: nvf-store
19/19 (`placed_containers_and_their_numbers`), nvf-net 76/76 (golden, the four items'
bytes), nvforever `online::` 154/154 (a take or a put, a drop or a pickup heard again
answered as the first; a box made after the snapshot back with its items; boxes gone,
moved and seeded; numbers reserved ahead). `tools/smoke verify`; smoke `online-server-start`,
`online-netbots-join`, `online-gate`, `online-flood`: 4 PASS. Live, on a copy of the
baseline database (schema 5 → 8, `.bak` written) and a netbot as NetBot1:

- The first start: `placed: 0 rows kept ... 16 of the snapshot kept as rows for the first
  time; new run-time numbers from 0xFF000D9C`; **54 orphans**: `stash: 54 containers'
  rows name a run-time number no container has now` (of 167 containers' owners, 70
  run-time; 0xFF000008 … 0xFF000D9B), kept in the database and left alone. Most are likely
  bodies and boxes of runs that stopped before a snapshot, made when such containers were
  not kept [hypothesis].
- Stash steps (put 10 caps, take 4, take 1000 → 994 refused, put 5 Stimpaks, take 2 sent
  twice, take 4 caps sent twice, open): the take sent twice took 2 (3 left, not 1), its copy
  `heard again: Applied, answered as the first`; the refused take's copy got the same
  refusal. Drop sent twice: one reference, `Made` twice with the same number; pickup sent
  twice: taken once, its copy answered from the journal (after the fix).
- A box spawned (`spawn VLootStashToolboxGen02 1 at NetBot1`, 0xFF000DA6) after the last
  snapshot and filled (3 Stimpaks and its own item), then the server stopped hard
  (`taskkill /F`). Restarted: `placed: 22 rows kept: 20 stand as the snapshot had them, 0
  there again, 2 placed again (0 under a new number) ...; new run-time numbers from
  0xFF001D9C`; the box opened with the same contents; the next spawned box got 0xFF001D9E
  (no number given twice).

**Not checked live**: a placed container whose number another reference took (moved under
a new number: test only); a real game's client (netbot only); a crash in the middle of a
write (the transaction covers it; not provoked).

**Left**: the 54 orphan rows stay until an admin command clears them (none yet); a lost
connection's session holds its account until it closes (a netbot started again under the
same name is refused "playing already" until `kick`; as before, not changed here). A
character kept dead (the copied one) comes back with its items in a bag at its body, so
its stand-in holds none: as before.

### 26.47 Stage 5: the online state in parts, the frame in phases (2026-12-08)

Branch `online/state-split-0` (from `online/p1-server` after §26.46). No message, packet,
database or save format changes: protocol 179, schema 8, as §26.46 left them.

**1. The map** (`OnlineState`, `engine/nvforever/src/online.rs`: 80 fields before, 74 after;
the systems that use each group):

| Part | Fields | Used by |
| --- | --- | --- |
| Sessions (auth) | `sessions`, `accounts`, `gate` | `take_events`, accounts, creation, plugin sync, characters, chat, gm, standing, stash, trade, wagers, life, admin, ops, stand-ins, progress, the joining flow |
| PersistenceQueue | `ops`, `placed`, `snapshot` | ops, placed, snapshots, admin, events, vendors, stash, trade, wagers, life, characters, `take_events`, progress, drops |
| ServerCharacters | `characters`, `creation`, `life`, `needs`, `ledger`, `standing_sent`, `cloaked` | characters (124 uses, both roles: its `Kept` is also a player's game's), creation, life, needs, wagers, standing |
| ServerReplication | `repl` (the host's half), `areas`, `far`, `sent_npcs`, `npc_attacks`, `presence_made`, `doors_made`, `stash`, `checks`, `authority`, `hits`, `passages`, `zones`, `chats`, `gm`, `plugin_sync`, `campfires`, `talk_*` | the stream, areas, far fights, stash, checks, chat, gm, zones |
| ClientReplication | `repl` (the guest's half), `host`, `host_place`, `arrival`, `npcs`, `presence`, `presence_was`, `doors_heard`, `doors_was`, `host_disabled`, `unheard`, `hidden`, `numbered`, `looks_taken`, `wear_heard`, `wear_taken`, `predict` | the stream, follow systems, syncing |
| ClientPresentation | `host_lines`, `repl_hud`, `downed_at`, `told_respawn`, `revive_offer`, `revived_by`, `standing`, `tag_range`, `ended`, `ended_why`, `parting`, `left_lobby`, `joining`, `join_code`, `finding_since`, `key_refused`, `ai_was_off`, `joining_held` | screens, leaving, joining |
| Both roles | `link`, `peers` (154 uses), `name`, `base`, `port`, `friendly_fire`, `unlocked`, `strays`, `swept_at`, `doors_seen`, `door_used`, `doors_in`, `progress_in` | nearly every system |

**2. Resources taken out** (`online::state`, each its own commit, no change of behaviour):
`Sessions` (the session table, the accounts, the gate: the only part holding anything of
the log-in; inserted for both roles, a player's game uses only its `accounts`) and
`PersistenceQueue` (the operations' journal and writes, the placed containers, the
snapshots). Systems say in their parameters which they read (`Res`) and which they
change (`ResMut`). **Not taken out (left):** ServerCharacters, ServerReplication and the
two client parts. Their fields are used together with `peers` and `link` in the same
helper functions (often both roles' helpers, such as `characters::Kept` and `repl`), so
each would need those helpers' signatures changed first. The per-slot tables keyed by
`u8` slot (`peers`, `characters.last`, `standing_sent`, `cloaked`, the stash's, the
chat's, `repl`'s queues) stay keyed by slot; `sessions::release` clears every one of them
when the slot's session closes. Moving them to `SessionId` is left.

**3. The phases** (`OnlineSet`, `configure_phases`; chained after the physics):
Receive → Persisted → Commands → Simulate → Commit → Replicate → Follow → Progress.

- Receive: the link's events (`take_events`). Then, on the server, its players' messages
  sorted into each system's queue (`replication::receive`). This is the inbox part of the
  stream's writing, taken out of `host_side` as `host_inbox` and otherwise unchanged.
- Persisted: the database thread's answers, and the gifts waiting for a character
  (`ops_server`). This runs at the frame's start, before the commands, where it used to run
  after every command system.
- Commands: plugin sync → accounts → characters made; lives → stash → vendors; chat, gm,
  trades, wagers, zones, standing, drops and pickups (`replication::loose_server`, which
  the stream's writing used to call), the operator's commands.
- Simulate: NPCs shared → areas → far fights, respawn → events.
- Commit: the placed containers (`placed_server`), the world's snapshots.
- Replicate: the stream (its dismemberment, grass and corpse items first).

What changed in order: the server's commands now run before the world's step and the
stream. Before, they ran after the stream. A stream started anew now gets its rules and
animations in the frame it asked for them, not the next. **Left:** `keep_characters`
still runs after `progress` (Progress phase), not in Commit: it keeps what the progress
gave (rewards, XP) in the same frame. A player's game keeps its systems after the stream
as before (its "commands" are the server's answers).

**4. The world lent to the scripts** (`nvf_play::script::with_world`, a swap of the world
each time): 50 sites in `online/`. Merged where one command lent it repeatedly: a book
read or an ingestible used `n` times is now one lending, not `n`; a dungeon made anew and
its loot given is now one lending, not two. **Left**, listed: the reach checks per command
(stash 3, trade 2, wagers 1). Each is one lending per command, and the operation that
follows writes `sim.world`, so one lending per system would need the operations to work
on the lent world. Also left: characters' other 18 sites, admin 4, vendors 2, world 2,
needs 1, respawn 1, life 1, creation 4, campfires 2, the client's 2.

**5. An ordering bug found and fixed** (a commit of its own): the stash's, the trades' and
the lives' systems took their queue and only then found no world (or no scripts) and
returned, dropping the takes, puts, barters, crafts and respawn asks heard meanwhile. The
stakes' system dropped the stakes due and those waiting. Each now takes its queue only
once the world is there; the stakes go back to those waiting.

**Tests** (`cargo test -p nvforever -- online::`): `each_roles_schedule_builds_in_its_phases`
(the server's systems and a player's game's, each with the phases and the shared
systems, initialized as a schedule of their own: no cycle, no scheduler panic);
`a_command_heard_while_the_world_loads_waits_for_it` (a take, a craft, a respawn's ask
and a pickup, with no world: all still queued); `two_actions_on_one_container_in_one_frame`
(two players take from one box in one frame: 6 and the 4 left, the rest refused; one
pistol, one taker; the database as the world, three operations);
`the_same_commands_end_the_same_at_30_and_5_frames_a_second` (eight commands of two players
heard at the same moments, a repeat among them, run at 30 and at 5 frames a second: the
same holdings, the same database, the same answers).

**Checked.** Clippy (nvforever, all targets). nvforever `online::` tests 158/158.
`tools/smoke verify`; smoke `online-server-start`, `online-netbots-join`, `online-gate`,
`online-flood`: 4 PASS. Live, with the release-quick build on a copy of the baseline
database and a netbot as NetBot1: every stash step as in §26.46 (put 10 caps, take 4, take
1000 → 994 refused, put 5 Stimpaks, take 2 sent twice → 3 left, take 4 caps sent twice →
the same refusal), a drop and a pickup each sent twice (`heard again: Applied, answered as
the first`); no panic in any log.

**Frame times** (NVF-STATUS `frame_ms`, release-quick). The build before (the §26.46 tip)
and the build after ran side by side on this PC, each with its own copy of the database
and 30 netbots, over about 93 s with all 30 in:

| tick-hz | before: mean / median / p95 ms | after: mean / median / p95 ms |
| --- | --- | --- |
| 60 (the server.toml's), run 1 | 28.61 / 29.20 / 32.30 | 29.09 / 29.60 / 32.90 |
| 60, run 2 | 28.31 / 28.80 / 32.80 | 28.30 / 28.40 / 32.70 |
| 5 | 200.31 / 200.30 / 200.40 | 200.26 / 200.30 / 200.40 |

There is no regression. The two runs at 60 differ by as much as before and after do. Two
servers with 30 players each hold about 35 frames a second on this PC, and at 5 both hold
their 200 ms.

**Not checked live**: a world loading on the server while a command comes (the test
covers the systems; a live run would need the server's world reloaded under a player); a
real game's client (netbots only).

**Left** (stage 5's own list): the ServerCharacters, ServerReplication,
ClientReplication and ClientPresentation resources (the map above); the per-slot tables
keyed by `SessionId`; the reach checks' world lendings, as one lending per system with the
operations working on the lent world; `keep_characters` moved into Commit.

### 26.48 Stage 5, the rest: the server's and the client's parts, sessions for keys, orphan rows (2026-12-08)

Branch `online/state-split-1` (from `online/p1-server` after §26.47). No message, packet,
database or save format changes: protocol 179, schema 8 (the orphans' delete writes no
new table; its audit line is a row of the existing `audit`).

**1. Resources taken out** (`online::state`, each its own commit, no change of behaviour
unless said):

- `ServerCharacters`: `characters` (the kept characters; a player's game keeps its own
  there too), `creation`, `life`, `needs`, `ledger` (stakes), `standing_sent`, `cloaked`.
- `ServerReplication`: the server's half of the stream (`replication::HostStream`: the
  loose takes heard, rules and animations sent, grass, syncs asked, inside readiness,
  shadows, forced sends, dirty, ticks, the host's NPCs and poses, interest, changes sent,
  desyncs, effects sent), `areas`, `far`, `sent_npcs`, `npc_attacks`, `presence_made`,
  `doors_made`, `passages`. `Repl` keeps the inbox and the per-kind queues both roles fill.
- `ServerChecks`: `authority`, `checks`, `hits`.
- `ClientReplication`: `host`, `host_lost`, `host_place`, `arrival`, `npcs`, `presence`,
  `presence_was`, `doors_heard`, `doors_was`, `host_disabled`, `unheard`, `hidden`,
  `numbered`, `looks_taken`, `wear_heard`, `wear_taken`, `ai_was_off`, `joining_held`.
- `ClientPresentation`: `downed_at`, `told_respawn`, `revive_offer`, `revived_by`,
  `standing`, `tag_range`, `host_lines`, `repl_hud`. No server system has it in its
  parameters; nothing in it drives a character (the server's characters are
  `ServerCharacters`, changed only by the server's own systems).

`keep_characters` runs on the server in Commit (before the placed containers and the
snapshots). A character's messages go from the link's events straight to its queue, so
Commit takes those of its own frame. **Changed in order:** the XP and rewards the
Progress phase gives on the server are kept by the next frame's Commit (one frame later;
they are on the character already). A player's game keeps it after the stream as before.

**2. `OnlineState` left: 31 fields** (80 before §26.47, 74 after it), and why:

| Fields | Why they stay |
| --- | --- |
| `link`, `peers`, `name`, `base`, `port` | The link and the slots' players: both roles, nearly every system (`peers` is the wire's slot table). |
| `left_lobby`, `join_code`, `joining`, `finding_since`, `key_refused`, `ended`, `ended_why`, `parting` | The link's life on a player's game (`start_joining`, `stop_joining`, leaving, the plugin sync's end): changed together with `link` in its methods. |
| `friendly_fire`, `unlocked` | The server's rules as both roles hold them (`pub(crate)`, read outside `online`). |
| `strays`, `swept_at`, `doors_seen`, `door_used`, `doors_in` | Both roles' doors and the references a peer left, in `forget_peers` and the door systems with `peers`. |
| `progress_in`, `talk_serial`, `talk_in` | Inboxes filled by `take_events` for both roles. |
| `stash`, `chats`, `gm`, `zones`, `campfires`, `plugin_sync`, `predict` | Each a module's own state with its own type, used by one module's systems (and released by `sessions::release`): a resource each is a later, mechanical step. |
| `repl` | The inbox and per-kind queues both roles fill (`replication::receive`, `guest_side`). |

**3. Keys by session** (`nvf_net::sessions::SessionId`, where the wire is unchanged):
`standing::Sent`, `gm::Gms::told`, `zones::Zones::told`, `chat::Chats::last`, and
`life::Lives` `order`, `fell_at`, `dead` (held while the session is open, closing or not,
as before). **Left by slot, and why:** `peers` and the stream's queues (the wire's slot is
the key the messages carry), `cloaked` (handed to the link as slots, `set_cloaked`), the
characters' per-message tables (`intents_seen`, `parted`, `shots`, `fall_credit`,
`health_parted`, `xp_due`, `special_points`, `last`) and the checks' (`authority`'s hits,
moves, places; `hits`' crits, swings, reloads): each filled from a message by the slot it
came on, many times a frame, and cleared by `sessions::release` with the session, so a
new player in the slot never meets them; keying them by session would only add a lookup
per message.

**4. Reach checks** read the server's world itself: `fnv_game::online_fns::in_reach_of`
(what `Game::in_reach` does, on a world with no game round it). A take and a put
(`stash`), a barter menu and a barter (`trade`), a stake against an NPC (`wagers`).
**Left lent**, the rule being the game's: the steal's pickpocket rule, the theft's combat.

**5. Orphan container rows** (`orphans`, `orphans clear confirm` in the server's
console and window). `orphans` lists the containers' rows in the database whose
container the server has neither placed, kept nor in its world (count and list).
`orphans clear` without the word only shows them. With it, the database thread first
writes a copy (`VACUUM INTO <db>.bak-orphans-<seconds>`; refused if that file exists),
then deletes those rows in one transaction and writes an `audit` row ("forget-rows").
Only references the server made (dynamic ones) are deleted. `nvf_store` test
`owners_rows_go_only_after_a_copy`.

**Bug found and fixed** (its own commit): `orphans clear` without the word answered with an
error line naming the whole command, which read as if it had run; it now shows the list
as `orphans` does and says nothing was deleted.

**Tests** (targeted, release-quick): nvforever `online::` and the sessions' 200/200 (with
§26.47's four: the schedules built apart, a command while the world loads, two at one box
in one frame, 30 and 5 frames a second the same; the operations', sessions' and stash's);
nvf-net sessions 13/13; nvf-store `owners_rows_go_only_after_a_copy`. Clippy -D warnings
(nvforever, nvf-store, fnv-game; all targets). `tools/smoke verify`; smoke
`online-server-start`, `online-netbots-join`, `online-gate`, `online-flood`: 4 PASS.

**Live** (release-quick, a copy of the baseline database with a NetBot1 character, a
netbot): log-in; the stash's steps as in §26.46 (put 10 caps, take 4, take 1000 → refused
994, put 5 Stimpaks, take 2 sent twice → 3 left, take 4 caps sent twice → the same
refusal); a drop and a pickup each sent twice (`heard again: Applied`); `kick` (the
character saved, "left"); a new netbot logged in again (the character came back); the
server stopped by its PID (a crash) and started again: the container the operator had
spawned came back where it was, NetBot1 logged in again; `orphans` 54, `orphans clear`
(the old answer, fixed above), `orphans clear confirm`: 299 rows of 54 containers deleted
after `server.sqlite3.bak-orphans-<seconds>`; `orphans` then none; `stop` saved the
character. No panic in any log. (The copied character comes in dead, as in §26.47's
check; its items go to its body.)

**Frame times** (NVF-STATUS `frame_ms`, release-quick; the §26.47 tip `4ce9607e7` and this
branch side by side on this PC, each with its own copy of the database and 30 netbots,
about 93 s with all 30 in):

| tick-hz | before: mean / median / p95 ms | after: mean / median / p95 ms |
| --- | --- | --- |
| 60, run 1 | 33.98 / 34.20 / 40.70 | 33.61 / 33.60 / 39.60 |
| 60, run 2 | 32.73 / 32.80 / 39.60 | 32.79 / 32.55 / 39.20 |
| 5 | 200.30 / 200.30 / 200.40 | 200.26 / 200.30 / 200.40 |

No regression; before and after differ less than two runs of one build. Bevy's own
parallelism is not visible in these numbers: most of the server's systems still take
`ResMut<OnlineState>` (the 31 fields), so they still run one after another; the parts
taken out only let that change later. Not optimized.

**Not checked live**: a real game's client (netbots only; `ClientReplication` and
`ClientPresentation` are a player's game's, so only the build and the schedule test cover
them); a world loading on the server while a command comes (the test covers it).

**Left**: the 31 fields above (the module states as resources of their own is the next
mechanical step); the per-message tables by slot (above); the pickpocket's and the
theft's world lendings.

### 26.49 Netbots play an action script: every player action on the wire, judged by the server (2026-12-08)

Branch `online/netbot-actions-0` (from `online/p1-server` after §26.48). No message,
packet, database or save format changes: protocol 179, schema 8.

**What.** `netbot` takes an action script (`--script <file>` or `NVF_NETBOT_SCRIPT`; the
steps are listed in `engine/nvf-net/src/bin/netbot/script.rs`). Each bot named in it
(`@2 ...` for the second) plays its steps once logged in, with a player's game's own
messages only, and prints one line a step: the server's answer (`answered`, `REFUSED:
<why>`, or `no refusal heard`) and its state after (where it stands, its health when the
server said it, its stacks, the counts of the step's items). The older aids
(`NVF_NETBOT_STASH`, `NVF_NETBOT_DROP`, `NVF_NETBOT_PICKUP`) are short scripts now
(`script::shortcuts`). `NVF_NETBOT_NAME=<name>` names the bots `<name>1`, `<name>2`...:
a bot not named `NetBot<n>` is judged as a player (the server lets its own netbots skip
the hit rules and the place checks, `accounts::is_netbot`), so it also tells the server
its plugins (`PluginsPart`, the server's own manifest as its game's report) and, after
its sheet, sends its first character (`CharacterPart`) as a player's game does.

| Step | Messages | Seen live |
| --- | --- | --- |
| `wear`, `takeoff`, `wield`, `unwield` | intents EQUIP/UNEQUIP, the state's weapon and worn list | yes; one not held is refused ("put on, none held") |
| `use`, `spend`, `mods` | intents USE/SPENT/MODS | yes (Stimpak, water, ammo) |
| `drop <item> <n> [mods] [condition]`, `pickup` | `Loose::Dropped`, `Loose::Took` (with `xN` sent N times under one number) | yes, both answered once |
| `open`, `close`, `put`, `take` | `Stash` | yes (a body's loot) |
| `steal <npc> <item> <n>`, `sneak on/off` | `Stash::Steal`, the sneaking flag | yes: unnoticed or caught by the server's roll |
| `hit <target> ...` (an NPC or `player <name>`) | the hit, as a game sends it | yes: Chet hit back; a PvP hit (8 dealt, 2 after the armour) |
| `hurt`, `fell`, `respawn`, `revive` | `Progress::Hurt`, `Life` | yes: hurt 450 killed, the server's body and points, respawn with the kit |
| `barter-open`, `barter`, `craft` | `Trade` | yes: under the price refused, at it done; a craft without ingredients refused |
| `wager` (house, or `with=` players) | `Wager` | yes: a win within 3x, one over refused; a pistol for 20 caps between the bots |
| `say`, `near` (and `/commands`) | `Chat` | yes (`/god` on and off) |
| `goto <x y z>/npc/player/body/home` | the state, walking at a run | yes |
| `enter interior/world <cell> <x y z>` | the state's place: the door's other side | yes: Chet's store and back, "a door" |
| `waitchat`, `wait`, `pace`, `let`, `sync` | (a cue between bots; the items' sum) | yes |
| `talk`, `choose`, `leave`, `door`, `unlock`, `gm` | `Progress::Talk*`, the door and unlock messages, `Gm::Spawn` | `gm` yes; the others are sent, not checked |

**What a bot cannot do** (no client menus, no world of its own): it knows no prices (a
barter names the caps; the server's refusal says the price it allows), no merchant's
stock beyond the server's view, no door's other side (the script gives it, from the
data: `fnvtool esm decode` of the door's XTEL), no NPC it was not sent (the server sends
the NPCs of the bot's area; inside Chet's store none came, so `goto npc chet` fails
there, though barter, steal and hit pass the server's reach). A minigame is only its stake
and its result (`wager`); the server cannot know the game was played. Its health shows
only when the server sends it (`CharDelta`).

**The server's `bots`** puts scripted bots' lines (`NVF_NETBOT_SCRIPT` set) in its own
log. A scripted bot sends no state before the server puts it somewhere (or 5 s after its
log-in, when the server has no first-join point): no "change of place refused" at the
start.

**Smoke** `online-netbot-actions`: the server starts Tester1 and Tester2 (game masters by
`--admins`, so each spawns what it needs and the run holds for new and returning
accounts) with `tools/smoke/fixtures/netbot-actions.txt`; the first-join point, spawn
points and kit are the test folder's (`tools/smoke/fixtures/online-*.txt`). 30 lines
expected (the server's own for each action, the bots' for theirs), 6 forbidden (a panic,
an unsent step, a missed cue, a lost character, a refused move).

**Found in the live checks and fixed** (netbot, its own commits): the bot never sent its
first character, so the server knew none and refused every item move ("no character
known"); a cue heard before its `waitchat` began was missed; a bot that gave its weapon
away still wielded it; a dead bot still wore what was in its body. No server bug found:
every refusal seen was the rule's ("not the merchant's price", "the merchant no longer
has that", "no such stakes against it", "500 for a stake of 10, at most 30", "Player(n)
gives 1 of ..., holds 0").

**Tests**: netbot's own (the script's parsing, the shortcuts, the sync's items), not run
beyond clippy (the owner's word, 2026-12-04). Clippy -D warnings (nvf-net, nvforever; all
targets). `tools/smoke verify`; smoke `online-server-start`, `online-netbots-join`,
`online-gate`, `online-flood`, `online-netbot-actions`: 5 PASS (the new one on a new
database and again on its accounts coming back).

**Live** (release-quick, a copy of the baseline database, two bots as Tester1 and Tester2
against a server with the test folder's settings), the items §26.44-26.48 left "not
checked live":

| Item | Result |
| --- | --- |
| barter (§26.44) | under the price refused ("allow -110"), at it done; a sale done |
| recipe (§26.44) | a Stimpak made; again without the ingredients refused |
| steal (§26.44) | unnoticed once, caught once (the server's roll) |
| stake (§26.44, §26.45) | darts against the house: 10 staked, 25 paid, 500 refused; a trade between players: a pistol for 20 caps, each side's claim paid once and a claim with no stake refused |
| drop, pickup (§26.44) | each sent twice under one number: made and taken once |
| death (§26.44) | hurt 450: "died (the server's word)", a body with its 4 stacks, 2 points offered |
| item used (§26.45) | Stimpak and water: taken (99 left) |
| hit with a client (§26.45) | an NPC hit (Chet, 5) and hit back; a PvP hit |
| respawn (§26.45) | back at the mailbox with the kit; the body looted (10 rounds) |
| character saved at a kick (§26.43) | `kick`: "saves Tester1's character (left: 691 bytes, 5 item rows)"; logged in again with the same items (22 caps, 99 Stimpaks) |
| loot of a body | open, take 10 of 24 rounds, close |

**Not checked live**: a restock and an event's loot (time-driven: a netbot run is short);
a player moved out of an event's dungeon (bots can go through doors now, not tried); the
plugins' refusal and the log-in timeout kick; a real game's client (netbots only).

**Left**: a `goto` to the nearest NPC heard; the prices from the server's view (the barter
names its caps); `talk`, `door`, `unlock` checked against the server's answers.

### 26.50 Stage 6: the replication contract, a stream's generations and a snapshot's revisions (2026-12-08)

Branch `online/replication-contract-0` (from `online/p1-server` after §26.49). Protocol
**180**; the packets changed: Hello (the stream followed, after the token), Welcome
(the stream's number), the effect `Sync` (the count, after the feet), the new effect
`SyncStart` (tag 14); golden packets rewritten; no database or save change
(schema 8).

**Inventory (before).** One reliable stream a host-guest pair (`rel.rs`, go-back-N), its
number (`epoch`) chosen by the host. [observed in the code] Every Welcome, a doubled or
late one too, started the guest's side again (`hear_anew`) while the host's side went
on: the guest's `expected` went back to 0, every later frame was "a run after the one
awaited" and dropped, and the guest took nothing more while pings, poses and NPC rounds
(unreliable) still came. A Rel frame heard before the Welcome did the same at the
Welcome. A Hello again (a lost answer, a dropout both sides rode out) made the host start
a new stream every time. A sync was done when the answer `Sync{done}` came, whatever
came before it; the syncing screen also came down after 30 s and the arrival screen after
30 s, and a screen down was as good as synced. The host sent a reference's values in
`world_values`' order, Exists last: a guest's `apply` dropped the Enabled and Place of a
reference it had not made yet (`w.get` failed). A reference made and deleted before a
guest's first snapshot went to it as its Exists and its delete.

| Message | What it carries | Now |
| --- | --- | --- |
| `State`, `Actors`, `Inputs`/`MoveAck` | players' and NPCs' poses, prediction | unchanged: the fast pose stream, unreliable, the newest wins |
| `Npcs`, `Wear` | the host's NPC rounds (where, worn) | unchanged: rounds the newest wins, for NPCs past the change log's area; worn goes by `wear_as` as `Value::Look` does |
| `Rel` (changes, effects, the players' commands) | the object state, the snapshot, operations | the one apply path: `replication::apply_world` |
| `Door` | a door's open flag at once (the change log carries it too) | kept for its speed and the server's door check; applied through `apply_world` |
| `Unlock` | a lock opened, a terminal hacked | kept as the player's request the server checks (§26.20); the lock through `apply_world` |
| `Presence` (enabled, open lists) | the host's whole lists, paged, for drift | kept as the repair that needs no stream; applied through `apply_world` (`Flag::set`) |
| `Presence` (campfires), `Campfire` | the lit fires | unchanged: not an object's state |
| `Look`, `Names`, `Lines`, `Clock`, `Anim`, `Table`, `Hit`, `Revive`, `Progress` | players' looks and names, chat lines, the clock, events, requests | unchanged: no object state |
| `Hello`, `Welcome`, `Full`, `Who`, `Ping`, `Bye` | the session | Hello and Welcome name the stream (below) |

No message was removed.

**Generations.** A Welcome carries the stream's number (`Welcome { id, epoch }`) and a
Hello the one the guest follows (`Hello { token, epoch, name }`, 0 when it wants a new
one). The guest (`Session::follow`) starts its side again only for a number new to it;
the one it follows, or one of the last 8 (late on the way), changes nothing. The first
number heard (a Welcome or a frame before it) is followed and what came on it kept. The
host answers a Hello naming the peer's current stream with the same Welcome, no reset.
Each `RelReset` on a guest is a new generation (`Repl::generation`).

**Stalled stream.** `Reliable::stalled_for`: how long items have waited without the
acknowledgement moving on. Past `STALL` (6 s) while the peer is still heard (a peer
lost does not count, `fresh`), the host starts a new generation for it and names it in a
Welcome (the layer above sends the whole area again, as at any `RelReset`); a guest asks
for one (a Hello with epoch 0). Both report `Event::Stalled`, logged as a warning.

**Snapshot revisions.** The host's answer to an ask is `SyncStart{serial}`, the changes,
`Here`, then `Sync{serial, done, count}` on the one stream, in one frame. The guest counts
the changes after the start and is synced only when the start was its serial and the
count matches (`snapshot_whole`); a short count, an end without its start, or a stream
started again during it (`sync_failed`, `generation`) asks again (not sooner than 0.5 s
after the ask). The syncing screen that gives up after 30 s keeps asking behind it until
the answer is applied, and logs it then; the arrival screen asks again on the same cases.
A changed area during the sync asks again for the new one (as before); the old answer's
serial is no longer the one awaited.

**Making before components.** `world_values` puts Exists first. A guest holds a dynamic
reference's Enabled, Place, Open and Lock it has not made (16 a reference, 10 s) until
its Exists or Item comes, which brings them right after it (`hold_early`). The host sends
nothing of a dynamic reference deleted before the guest's shadow ever had it
(`gone_unseen`; a shared item is not skipped).

**One apply path.** `apply_world` writes enabled/deleted, place, open, lock, a reference
made and a dropped item; `apply` keeps only an actor's slow state (life, anim, look).
The door message, an unlock and the presence lists go through it.

**Bug found by the tests**: `hold_early` held again what it had just spliced after an
Exists (the reference is in the world only after the item is applied). Fixed in its own
commit.

**Bugs found live** (a server stopped hard and started again with bots connected), each
fixed in its own commit:
- The bots' Hellos sent while the server was starting reached it one after another, and
  each after the first, naming the old server's stream, made the server start yet another
  stream. The bot followed the first Welcome and sent its log-in on that stream, and the
  next Welcome threw it away. The host now keeps a guest's stream on which the guest has
  sent nothing yet (`Peer::spoken`), whatever stream its Hello names.
- `accounts_server` took the account messages and returned while the server's character
  store was not open yet (a server's first frames), so the log-ins sent at once were lost
  and the players were sent away after `login-seconds` (180 s). This was there before this
  stage. What they send now waits for the store.
- A server started again that gave a guest its old slot back said nothing: `Welcomed`
  came only for a new slot, so neither a bot nor a game's client logged in again. A
  Welcome naming a stream far from the one followed (the host names a known guest's new
  streams by the next numbers, and a random one only for a player new to it) is a new
  welcome in the same slot too.

`netbot`: `NVF_NETBOT_SILENT=<at>:<for>` (the first bot sends and reads nothing for a
while, then goes on with the same socket and token); every bot prints when the server is
lost and back. A bot welcomed again tells the server its plugins again.

**The six checks.**

| Case | Tests | Live |
| --- | --- | --- |
| packets reordered and doubled | `rel`: `items_arrive_once_and_in_order_through_reorder_and_doubles`; `data_before_the_welcome_is_kept` (frames again) | not provoked |
| data before the Welcome | `data_before_the_welcome_is_kept` | not provoked |
| the handshake's answer again | `a_welcome_again_keeps_the_stream`, `a_hello_again_on_the_same_stream_keeps_it`, `a_hello_that_crossed_the_welcome_keeps_the_stream` | a bot silent 8 s: lost and back, its stream went on with no reset, its script answered after |
| an area changed during a sync | `snapshot_whole`, `an_ask_goes_again_when_its_answer_cannot_come_whole` | not provoked (a netbot has no syncing screen) |
| made and deleted before the first snapshot | `made_and_deleted_before_the_first_snapshot_is_not_sent`, `a_reference_is_made_before_its_components` | not provoked |
| connection lost, server started again | `a_guest_back_with_a_host_started_again_hears_its_streams` (welcomed again in its slot), `a_guest_speaking_at_the_new_hosts_welcome_is_heard`, `a_stalled_stream_starts_again_and_the_guest_converges`, `a_guest_whose_stream_stopped_asks_for_a_new_one` | 5 bots (3 NetBots, 2 scripted) through a hard stop and a start 3 s later: lost, back, welcomed again, logged in again; both scripts finished (73 and 19 steps, none not reached) |

A bot joining while others played: 3 NetBots joined 70 s into the scripted bots' run,
the whole area went to each. No "stopped while it was still heard" in any run.

**Measured** (the build before, `cdd8964c3`, and this one side by side, 30 netbots,
100 s, tick 60): frame_ms mean 28.67 / 28.18, p95 33.3 / 32.3; the server's output
437 / 402 KB/s; per bot heard 1427 / 1288 KB. A join (one bot, its first 15 s): 163 KB
heard either way.

**Not checked live**: a real game's client (netbots only; its side is checked by the
tests: the syncing screen's ask, the snapshot's count, the early buffer); reordered or
doubled packets on a real network; a stalled stream (no way to make one live without a
fault injector).

**Left**: the arrival screen still comes down after 30 s without an answer (the change
stream goes on, and its ask goes again on the same cases); `Wear` writes worn items by its
own path (`wear_as`, as `Value::Look` does); the six cases at the level of a whole server
and client together (a fault-injecting link for netbot).

### 26.51 A server restart the players wait for, and a registration logged in to again (2026-12-08)

Branch `online/client-return-0` (from `online/p1-server` after §26.50). Protocol **181**:
the new message `Restarting` (tag 28, no body); golden packets rewritten; no database or
save change (schema 8).

**What happened.** The owner checked a real client across a server restart (build
`e54bde47a`): after the server's process was taken down hard and started again, the client
came back by itself (stage 6 holds on a real client); after the window's `stop` it showed
the game's box "The server has ended the game." and went to the main menu. [observed in
the code] The two cases differ on the wire:

- **`stop`, or the window closed** (which sends `stop`): the server saves every player
  (`characters::send_on_leaving`) and drops its link, which says `Bye` (id 0) to every
  guest three times (`BYE_COPIES`). A guest's link takes it as `HostGone` at once; the
  game sets `ended`, `leave::guest_leaves` stops joining and goes to the main menu, and
  `leave::tell_ended` shows the box there. Nothing waits for the server.
- **A hard stop** (the process killed, a crash): no word. The guest's link marks the host
  lost after `LOST_AFTER` (4 s, "Lost the server: reconnecting" in the corner), says Hello
  every `HELLO_EVERY` with its token, and drops its stream (`rel.fresh`); a server that
  answers within `GRACE` (120 s) welcomes it again (a far stream number: `Welcomed`), the
  game logs in again with the account it had (`accounts::welcomed_again`), its plugins are
  checked again, and it syncs. After `GRACE` without an answer it is `HostGone`, as above.

**Restart.** The server's `restart` command (console, the window's new **Restart** button,
or typed in the window): the world is kept in the database first (as `save`; at most
`RESTART_SAVE_WAIT`, 30 s, then without it), then the server quits with exit code
**75** (`admin::RESTART_EXIT`) after telling every player `Restarting` (three copies, as a
goodbye, and no goodbye: `Link::restarting`). A guest that hears it is lost at once
(`Event::HostRestarting`; one event for the copies), writes "The server is restarting:
waiting for it to come back" in the corner (the lang files have it in every language),
and goes on as after a hard stop: Hello until the server answers, welcomed again, logged
in again. No box. If no server answers within `GRACE` of the word, the box comes as
before. The window starts the server again when it ends after a `restart` (its own, or
exit code 75 from one typed at the server's console) and the window is not closing; it
gives a restarting server 60 s to end before it ends it. A console server only quits with
75: a script around it may start it again. `stop` is as before.

**Found on the way** (the real client's live check, before the change): a client that
registered its account in this run sent `Register` again after the server came back, was
refused "that name is taken", and was not logged in (a windowed game would show the log-in
screen again; `--account --register` stayed out). A taken answer now turns the kept
credentials into a log-in (`accounts`, separate commit).

**Tests.** `nvf-net`: `a_guest_waits_for_a_host_that_restarts` (three copies give one
event, no `HostGone` before `GRACE`, the new server's Welcome gives `HostBack` and
`Welcomed`, a restart with no answer ends after `GRACE`), the golden packets; the lang
files' check that every translated text has a line.

**Live check, 2026-12-08** [observed: the server window (`nvf-server`, release-quick)
on a copy of the owner's baseline database, port 47971, a real headless client
(`--play --headless --join --account --register`, home of its own, `NVF_REPORTS=0`) and 2
netbots; the window's test aid typed `restart` at 150 s and closed the window at 420 s;
run once again from a fresh copy after a click in the window spoiled the first]:
- `restart`: the world kept (snapshot 2) 0.6 s after the command, exit code 75, the window
  started the server again; the client logged "The server is restarting: waiting for it
  to come back", was back 3.6 s later, welcomed again and logged in to its account
  ("logging in to", not "registering"); both netbots back and welcomed again. No box.
- The window closed (`stop`): the client went to the main menu with "The server has
  ended the game." as before.
- Before the change, with the build `e54bde47a`: a hard kill and a start 5 s later
  brought the client back by itself, but its account, registered in that run, was refused
  ("that name is taken") — the bug above; a `stop` gave the box.
- Not shown by a headless client: the corner text on screen (its line is in the log), a
  new character's menus (`creation: ... making one` never ended headless).
- Smoke: `online-server-start`, `online-netbots-join`, `online-gate`, `online-flood`,
  `online-netbot-actions` pass. `fnv-util`'s `shipped_language_files_match_the_words_
  nvforever_writes` fails already on `online/p1-server` (the V.A.T.S. row's note changed
  without its lang lines); not touched here.

### 26.52 Stage 7: bounded queues, three lanes, and a defined answer to load (2026-12-08)

Branch `online/load-limits-0` (from `online/p1-server` after §26.51). Protocol **182**:
a reliable packet names its lane (`Msg::Rel::lane`, a byte after the stream's number);
golden packets rewritten; no database or save change (schema 8). The fix to the
`fnv-util` lang check that §26.51 left failing is here too (`82da1075d`: the V.A.T.S.
row's note in the five lang files as `vats_classic.rs` writes it since the rename
`f5b786f2b`; the check is not loosened).

**Inventory (before).** [observed in the code] One reliable stream a host-guest pair
(`rel.rs`, go-back-N) carried everything: the world's state and a snapshot, chat,
notices, barter, stakes, accounts, a plugin list and file chunks, in one order. Its queue
had no bound: a player who took nothing kept every item the server pushed (only the
6 s stall of §26.50 started it again). A receiver threw away every run after a lost or
overtaken packet. A tick read every packet waiting, however many. The transport kept a
traffic count for every address it ever heard. Nothing showed a queue.

**The wire** (`net/wire.rs`). Under the transport: a UDP socket, a UDP socket with
noise (netbot's `NVF_NETBOT_NOISE=loss=5,dup=2,delay=80,jitter=60,rate=20,seed=1`:
percents, ms, KB/s, both ways), or a simulated network (`SimNet`, `SimPort`;
`Session::host_sim`, `join_sim`) with its own clock and per-address noise: loss,
copies, delay, jitter (reordering) and a narrow pipe (a rate; past 250 ms of backlog it
drops). The tests drive it step by step. The transport forgets the traffic counts of
addresses unheard for 60 s.

**Lanes and limits** (`rel::Lanes`, `repl::lane_of`). Each pair has three streams, each
in order in itself:

| Lane | What rides it | Limit a player (default; server.toml) | When it runs over |
| --- | --- | --- | --- |
| State | the world's state: changes, digests, effects (a snapshot's start and end, creations and their components), carried and loose items, life | 16,384 items / 8 MB (`state-queue-kb`) | first time: a new generation, the whole state sent afresh in place of what waited (`Overflow::Restarted`, `RelReset`); again within 60 s: the player is sent away |
| Operations | chat, notices, GM, barter, stakes, shared containers, accounts | 2,048 / 512 KB (`ops-queue-kb`) | the player is sent away (`Overflow::Closing`) |
| Bulk | the server's plugin list and file chunks (host to guest) | 4,096 / 4 MB (`bulk-queue-kb`) | a file window waits for room (`plugin_sync`, `Link::room`); past it, sent away |
| (a guest's own lanes) | what a game sends its server | the same | the item is dropped, logged (`Overflow::Dropped`) |
| (unreliable) | states, NPC and actor rounds, hits, animations | none queued: sent each tick, the newest wins | lost on the way, replaced by the next |

A tick sends operations first, then state, then bulk, each at least a packet, so a
snapshot's lost packet or a download holds no answer back. "Sent away" is the link's
`Event::Overflow`: the server kicks the player's session with the reason ("its
connection carries too little: its state queue did not drain"; its character is kept as
at any leaving); if the game does not, the link sends it away 5 s later. A lane past 75 %
is an `Event::QueueHigh` warning once, until it is under half again. A stream seen
stopped (§26.50) a second time within 60 s sends its player away too (below).

**Budgets.** A tick reads at most 2,048 packets, and none while 20,000 events wait
untaken (a stalled frame): the rest wait on the socket, whose losses the reliable lanes
mend (`RECEIVE_BUDGET`, `EVENTS_HELD`; `net` shows the ticks that left packets waiting).
A receiver keeps up to 1,024 items (128 KB) that came ahead of a gap and hands them on
when it is filled.

**Seeing it.** The server's `net` command: the limits, the ticks that left packets
waiting, and each player's lanes (items, KB, the oldest wait). NVF-STATUS: each player's
`queue` (`state`, `ops`, `bulk` as [items, bytes], `oldest_ms`), and `queued_items`,
`queued_kb` for all. The log: the limits at the start, `QueueHigh` and `Overflow` lines.
The keys are only in `tools/online/server.toml` (the example); a server.toml without them
takes the defaults.

**Bugs found** (each its own commit):
- [observed: a load test] A receiver threw away every run past a gap: a 1.2 MB first
  state on a link with 5 % loss and 20 ms jitter came at some 13 KB/s (`ebf95e528`).
- [observed: the live check] A guest took the host's stream before its Welcome: on a
  reordering link the plugin list came first, the Welcome after it was taken as a new
  server's, the list was waited for anew and never came again; four noisy netbots of five
  never logged in. A real client's `plugin_sync` does the same. A guest now drops a
  reliable frame until it is welcomed, and one of a stream far from its own (a restarted
  host whose Welcome is on the way) (`a29d2690a`).
- [observed: the live check] A client on an 8 KB/s link had its stream seen stopped
  every 6 s, and each time the whole area went to it again, until the log-in limit sent
  it away after 3 minutes. The second stop within a minute now sends it away with the
  reason (`4c72f8cb8`).

**Tests** (`nvf-net`, on the simulated network): a slow player (16 KB/s) beside fast
ones (the fast get 1,500 state items, the slow one's chat passes its backlog within
0.6 s, its queue keeps to its limit, its state in order); a state lane that runs over
(sent afresh, then sent away, nobody else touched); an operations' lane that runs over;
a guest's own lane; loss, copies and reordering both ways; a 1.2 MB first state while 20
join at once on a lossy link; a flood of junk (1,000 packets a tick: no event, no record,
a chat line late by under 0.3 s); the world's state on one lane in order (the stage-6
contract); the Welcome before the stream over 39 seeds; a stream stopped twice; frames
in reverse (`rel`). nvf-net 101 tests, the golden packets.

**Live check, 2026-12-08** [observed: release-quick builds on copies of the owner's
baseline database, the test folder's server.toml settings on ports of their own, the
owner's own server running on the same PC; `NVF_REPORTS=0`]:
- *Before and after side by side* (the build `d0c77a9f1` and this branch's first build
  at once, so the machine's other load falls on both): 30 netbots (`bots 30`, joining at
  once), then 5 netbots with 5 % loss, 2 % copies, 80 ms delay and 60 ms jitter, 3 on an
  8 KB/s pipe and 2 playing the action script (§26.49) on each.

  | | before (`d0c77a9f1`) | after |
  | --- | --- | --- |
  | 30 bots: frame (mean / p95) | 20.0 / 20.7 ms | 20.0 / 20.9 ms |
  | 30 bots: sent / heard | 1,782 / 98 KB/s | 1,773 / 99 KB/s |
  | all: frame (mean / p95) | 22.7 / 24.7 ms (39 players) | 21.3 / 23.3 ms (36 players: the bugs below) |
  | memory over 8 minutes | 1,685–1,748 MB | 1,685–1,756 MB |
  | the action script | 73 + 19 steps, 4 + 2 refused | the same |

  The old netbot puts no noise on its packets, so the old server's extra bots were
  plain. The new one's showed the two live bugs above: four noisy bots of five never
  logged in, and the slow ones' streams started again every 6 s.
- *After the two fixes* (this branch's last build, alone): 30 netbots, then 5 noisy
  ones, 3 at 8 KB/s, 3 at 64 KB/s with 1 % loss and the 2 scripted ones (43 players):
  every bot logged in and stayed its 300 s, the slow ones too (their pipe dropped 86 %
  of what came, the unreliable rounds; their lanes stayed near empty); frame 17.5 ms
  mean; memory 1,704–1,743 MB over 7 minutes, flat; all players' queues together at most
  215 items and 107 KB; `net` showed every lane at 0–5 items; no tick left packets
  waiting; no overflow. Each of the 13 joining at once had its stream seen stopped once
  in its first 7 s (the area's first state to all of them) and none again.
- Smoke: `smoke verify` fine; `online-server-start`, `online-netbots-join`, `online-gate`, `online-flood`, `online-netbot-actions` pass (release-quick, this branch's last build).

**Not done, left for later.** Selective acknowledgements (a sender still sends again
everything after a gap; the receiver's keeping of what came ahead makes it cheap);
bounds on the unreliable traffic to one player (a slow pipe drops most of the rounds;
a lost player is sent rounds until `GRACE`); a sending budget per tick for all players
together (each player gets 4 reliable packets a tick, each lane at least one); limits by account role; a real client on
a lossy link (the netbots stand in for it: their link layer is the game's). The
1.2 MB first state is a test case; a real area's first state was not measured on a
lossy link.

### 26.53 Items gone after a restart: a client that never asked for its character again (2026-12-09)

Branch `online/reconnect-items-0` (from `online/p1-server` at §26.52). No protocol, database
or save change (protocol 182, schema 8).

**What the owner saw** (builds `765c9574b` and `d0c77a9f1`, a real client): after the
server's Restart, the items the player then clicked in the Pip-Boy (put on, took off,
used) were gone from the inventory; after leaving and joining again they were back.

**Reproduced** [observed] with the old build, a real headless client and a copy of a
database (a character with 19 item rows): the client logged in, the server restarted
(`restart`), the client came back by itself; it then took off two worn items, put one on
again, used one ammo item and took off a third. The four forms read 0 on the client
(`getitemcount`) from then on; the server logged `holdings: player 2's intent … not
taken: no character known` for each, and its gate dropped the client's state as `no
character yet` for the rest of the run. The database kept all 19 rows and their counts:
**nothing was lost on the server**, only the client's view (and the player was never seen
by the others after the restart, the same cause).

**Cause** [observed in the code]. A guest's character state (`characters::Kept` on the
client: `ready`, `sent`, `asked`, the holdings tracker) was made once per run. After a
restart (or the server killed and started) the client is welcomed again and logs in
again (§26.51), but `ready` was still set, so it never asked the new server process for
its character; the server, with no character for that player, refused every holdings
intent and answered each with a `CharDelta` of count 0 for that form (its "the truth is
0" reply), which the client applied. A full rejoin starts a new run of the client state,
asks, and gets the kept character with its items. In the code since the server holds
the players' holdings (the 0 answer) and visible since a client could come back to a
restarted server by itself (§26.50/§26.51, `e54bde47a`, `d0c77a9f1`).

**Fix** (`da7d96744`). On `Welcomed` a guest calls `Characters::server_anew`: the
tracker (its intent serial kept, so the new server's answers cannot match an old
intent), `ready`/`sent`/`asked`, the level and parts state and trade takes start again,
so the character is asked for as on a first join. The server sends a refusal's
`CharDelta` only when it knows the character's count; with no character it sends
nothing (an intent the server cannot judge no longer zeroes the client). A lost link
that comes back to the same server process (no restart) is unchanged: the same session,
its character still there.

**Checked**: the test `a_server_started_again_is_asked_for_the_character_again`; live,
the new build, the same database copy and clicks, in three ways: `restart`; the
server's process tree killed and started again; the client process frozen 15 s (the
server marked it lost and then back). In all three the four forms kept their counts on
the client (1, 1, 1 and the ammo 93 → 92 by the use), the server logged no refused
intent, and the database had the same 19 rows with the clicks applied (worn flags, the
ammo 92).

### 26.54 Stage 8A: the world's revisions, one truth per kind of data, passwords off the writes (2026-12-09)

Branch `online/save-revisions-0` (from `online/p1-server` after §26.53). Database
**schema 9** (from 8, migrated by itself at the start; the old file is copied to
`server.sqlite3.bak-<date>` first, as every migration): `world.rev`, the table `facts`
(`id, ref, kind, rev, at, detail`, indexed by `rev`), the meta key `world-days`. No
protocol or save change (protocol 182).

**Inventory: what the server writes, where, when** [observed in the code, before the
change]:

| Data | Kept in | Written | Hole found |
| --- | --- | --- | --- |
| Character (sheet, level, XP, place, life) | `characters` row | every minute, on leaving, `save`/`stop` | XP, a level, a death up to a minute old lost by a crash |
| Character's items | `items` (owner `character`) | each operation, in its transaction (§26.44) | none |
| Container, body, merchant contents | `items` (owner `container`) | each operation; none means the snapshot's | an operation whose write failed while a snapshot was taken after it: the snapshot held its world side (a put into a container with no rows yet), the database not: a dupe at the next start |
| Loose drops, placed containers, stakes | `loose`, `placed`, `stakes` | each operation (§26.45-26.46) | none |
| NPCs' deaths, locks opened, respawn clocks, resets | the snapshot only (every 5 min) | the snapshot | a crash put back the world of the last snapshot: an NPC killed after it stood alive again with its inventory while the weapon it dropped, taken by a player, was in the player's rows (a dupe); a container reset after it had its old contents |
| The world's clock | the snapshot | the snapshot | older than the characters after a crash |
| Accounts | `accounts` | on the store's thread, in its batch's transaction | Argon2 (a few hundred ms) held every write of the batch back while it hashed |
| Operations journal | `operations` (unique op id) | with the operation | none: an operation sent twice is applied once |

**Who is the truth** (`server::revisions`, its module notes): a character: its row; a
container's contents: its rows, else the snapshot's; loose items, placed containers,
stakes: their rows; the rest of the world: the newest snapshot, then the facts of the
revisions after it, in order; the world's clock: the snapshot's, moved on to
`world-days` when that is later.

**What changed**:

- **Revisions.** The server counts a revision up: a snapshot asked for holds the
  current one and the next begins; a start goes on from the highest the database
  names. A **fact** (an actor that died, with its body where it lies and its
  contents as rows; a lock opened; a respawn clock started; an object reset) is kept
  within the respawn round (2 s) of its happening, under the current revision; a
  snapshot of revision `n` takes the facts of `n` and before away in its own
  transaction. At a start the facts newer than the restored snapshot go back on it,
  once and in order, each safe on a world that has it already (a dead actor is not
  killed twice, an open lock stays open, a clock keeps its start). A death put back
  runs the actor's death as the game does (its OnDeath script runs again: the
  world's script state of after the snapshot was lost with it).
- **A snapshot after its operations.** A snapshot's bytes go to the database only
  once every operation applied before it is kept (`Snapshots::made`/`release`); a
  restart waits for that. The characters are saved when a snapshot is asked for.
- **Characters saved soon**: 2 s after XP, a level or a death (`SAVE_SOON`), with the
  world's days (`world-days`).
- **Passwords off the writes**: Argon2 runs on two threads of their own
  (`AUTH_THREADS`), each reading the file on its own connection; the account is made
  (its name checked again) or the log-in noted on the store's thread; the answer goes
  to the session that asked.
- **Unfinished operations at a start**: none can be: an operation's two sides are one
  transaction; a server that falls before it has neither, after it both. A start only
  puts the facts back.

**Checked**: nvf-store 24/24 (facts go with their snapshot; a schema 8 file migrates
and keeps its world; a crash in the middle of a batch keeps no half of an operation;
log-ins do not hold writes back, a name registered twice at once is made once);
revisions and ops tests (facts read back, clocks started between two looks, facts newer
than the snapshot put back once and in order; a snapshot waits for the operations made
before it); clippy. **Live** (release-quick, a copy of a schema 8 database, 4 netbots
each dropping, picking up, dying and looting its body 25 times with one tracked item,
80 of it given at the start plus the 10 the database had): the server's process tree
killed 3 times in the middle of it, and once Chet killed (`run 00104C79.KillActor`)
before the first kill. The database's total of the item (characters, containers,
loose, stakes) was 90 before and after every kill, after every start and at the end,
while its places changed (at the first kill: 4 in characters, 78 in bodies, 8 loose);
the start after the first kill put back the 1 fact (Chet dead, his clock) on snapshot
revision 1, Chet's body had its 6 rows once; every start's `loose:`/`placed:` lines
named every row. The migration made `server.sqlite3.bak-<date>`.

**Not done**: a fact for every kind of world change (a door's open state, a script's
variables, a quest stage: still only the snapshot's, up to 5 minutes old after a
crash); a crash test of the whole server process at chosen points inside a frame
(the tests stop a store in the middle of a batch; the live check kills at random).

### 26.55 Stage 8B: a headless server adds no presentation-only plugins (2026-12-09)

Branch `online/headless-split-0` (from `online/p1-server` after §26.54). No protocol,
database or save change. Single player and a client are unchanged: a game that draws adds
every plugin in its old place and order.

**Inventory: what `--server` made only to be drawn** [observed in the code and the
server's log, before the change]. The headless game (P8, §25) already had no window, no
GPU, no textures (one white pixel each), no grass, no LOD, no distant terrain; every
shape's mesh and material were made and then taken off once its bounds were known
(`headless_draw`). Still added, each with its systems every frame:

- shaders and screen effects: fog, haze, aerial perspective, eye adaptation, image space,
  ambient occlusion's lighting hook, light shafts, heat haze, the sky's look, the cloud
  shadows, the sun's visibility factor;
- shadows: the sun cascades' anchors, rate and thin-caster plugins, the placed lights'
  shadows and their detail, terrain shadows, the sun's height field;
- water's look: reflection cameras, ripples, underwater caustics; the night sky; the map's
  render; distant lights; decals; the VATS highlight; refraction counts;
- the particles (emitters simulated and their geometry built every frame on the server);
- the pipelines' warm-up, disk cache and blit warm-up. The warm-up drew every start mesh
  unculled under the loading screen, so on the server about 3,700 start shapes never had
  bounds and kept their meshes and materials for the whole run (`headless_draw` takes
  them off only once bounds are known; the log said `pipeline prewarm: 3691 meshes drawn
  unculled` and no `headless: … shapes not drawn` for them).

**What changed** (`presentation.rs`): `presentation::drawn(on, plugin)` adds a plugin in
its place only when the game draws. Wrapped, so a headless game makes none of their data
(not made and then stripped): fog, haze, aerial perspective, underwater caustics, ripples,
the night sky, the map's render, ambient occlusion's lighting hook, light shadow detail,
distant lights, blit warm-up, the pipeline disk cache and warm-up, the cascades' anchors,
decals, the VATS highlight, refraction counts, the particles. Each was checked to make
nothing the simulation reads (its types its own, read only by another wrapped plugin, or
read as `Option`). A first try also left out eye adaptation: the A/B run's log showed
`graphics::apply is not run: Res<EyeCurve>` (the headless game skips a system whose
resource is missing, `stray_commands`), so it stays. Both servers' logs name the same
skipped systems otherwise.

**Found on the way** (`71e62f5dc`): with the leaner server the smoke scenario
`online-netbot-actions` failed: the barter's `Done` came after the merchant's new view.
Both go on the Ops lane in the order sent; an operation's answer is sent only once the
database has it (§26.54), the container's view as soon as it changed, so which came
first was a race between the store's commit and the frame (the drawn server, a little
slower a frame, still sent the answer first). The view also showed a change a crash could
take back. Now a container written by an operation not yet kept has its view owed until
that operation is kept (`Ops::unsaved_containers`): the answer always comes first and no
view shows an unsaved change.

**Not done, left for later** (each is read by the simulation, the settings or another
kept plugin, so leaving it out needs its readers changed first): the per-shape meshes and
materials themselves (made by the model spawner every game shares, then stripped); image
space, sky look, cloud shadows, the sun's visibility, light shadows, mesh-terrain blend,
terrain LOD, the sun's height field, terrain shadows, distant objects, frame generation,
anti-lag, shadow rate and thin casters (the settings page or `graphics` read their
resources); the lights (stealth reads the light at an actor), water's reflection
(water reads it), the particles' emitter components (put on by the world, a small
component each, never simulated now).

**Measured** (release-quick, a copy of the same database, the server before = `p1-server`
`16956667f` and after side by side, frames as fast as they go, `NVF_SERVER_HZ=0`):

| | before | after |
| --- | --- | --- |
| start (loading screen down; side by side, warm files) | 4.52 s | 4.59 s |
| start's cells to draw | 2.78 s | 2.74 s |
| idle frame | 5.23 ms | 5.10 ms |
| idle memory | 1,527 MB | 1,513 MB |
| 30 netbots, 180 s: frame mean / median / max | 5.38 / 5.30 / 6.5 ms | 5.28 / 5.20 / 7.1 ms |
| 30 netbots: memory | 1,552-1,592 MB | 1,534-1,550 MB |
| start shapes left drawn | ~3,700 | 0 (3,074 taken off) |

Two cold starts side by side differed by 2-3 s either way with the files read
concurrently (the one started second waited on the disk); started together with warm
files they are the same. The gain is small: the headless server was already lean (P8's
stripping, the earlier lean-server work); what remains is the simulation.

**Checked**: the tests `a_drawn_plugin_is_added_only_to_a_game_that_draws`,
`a_containers_view_waits_while_its_operation_is_unsaved` and the ops and revisions tests; clippy;
`smoke verify`; the five online scenarios; **the same results headless and drawn**: the
netbot action script (92 steps: equip, use, drop and pick up, crafting, a door, barter, a
steal, hits, stakes, a trade between players, a death, a respawn, a body's loot) against
the new server headless and with `--server-window` (every plugin added), side by side:
every step answered the same but the merchant's random stock and the steal's roll (59
against 39 caught, 15 against 39 unnoticed: the same chance); the order of a step's
answers within a frame differs. A real headless client with a kept character (the
reconnect check of §26.53) on the new server: it took items off and put them on, the
server was restarted, the client asked for its character again and kept every count
(92, 1, 1, 1 before and after; the database has the same, worn marks as worn).

### 26.56 Player ids, step A: the server's tables by session, not by slot (2026-12-09)

Branch `online/player-ids-0` (from `online/p1-server` at the build-speed merge). No
protocol, database or save change.

**The rule.** A slot is the link's address of a player and nothing more: a number the
link gives the next player once the last one in it is gone. What the server keeps of a
player is kept by its `SessionId` (the slot and the link's generation for the player in
it, §26.43), so a new player in the same slot never meets what was left of the last one,
whatever order the frame's events come in. A slot is turned into its live session only
by the sessions table (`Sessions::session` / `current`), where a message, a state or a
step is taken; what goes to a player goes to its session's slot (`SessionId::slot`).
Every table released by `sessions::release` with the session, never by "who is here now".

**Done** (`16bf1eb4d`, `cda341242`, `5c8be92b1`):

- the refusals (`checks`), the paid rounds, criticals, sneak and swing watch (`hits`),
  the movement authority's places, trips, holds and falls (`authority`), the Hardcore
  needs' timers (`needs`);
- what the server sent a player of its plugins and the bytes it served (`plugin_sync`),
  who watches each shared container and the views owed (`stash`; a watcher is kept while
  its session is live), the campfires asked for (`campfires`);
- the accounts' per-player state: told it needs an account, when it joined (the log-in
  limit), its plugins' word, when a refused game is sent away; a check under way is
  released by its own session.

Already by session before (§26.43-§26.54): the gate's buckets, the operations' journal and
replies, chat, GM notices, zones, deaths and respawns, standing.

**Left of step A** (each still keyed by the slot, each released by `release` with the
session, so no stale entry is reachable today; they are what makes the rest long):

- `characters::Kept` (about 25 tables, 74 uses: the kept character, its saves due,
  returns, intents, shots, crimes, XP, SPECIAL points...) and `server::ops::Holder::Player`
  (an operation names a player's holdings by slot): one change, ~1 day, with its tests;
- `wagers::Ledger`: a stake names its players by the wire's slot (`repl::Wager::with`),
  so it moves with step B;
- the replication stream and areas (`replication` shadows, sent times, poses, interest;
  `server::areas`), `predict` (its queues and the physics' remote characters,
  `nvf_play::phys::remote`, keyed by slot): per-connection state of the stream itself,
  ~half a day;
- `creation`, the `*_in` queues (`stash_in`, `trade_in`, ... shared with the client's
  game, which fills them with 0), `talk_in`, `doors_in`, `progress_in`, `cloaked`;
- `OnlineState::peers`: the one table both sides share (a puppet's reference is
  `PUPPET_REF + slot` on a player's game). It is the network-address table today and
  becomes the public id's in step B.

**Step B, planned, not started** (protocol 183; estimate 2-3 days with the rest of A):

- *The public id is the character's.* Checked: a `CharacterId` is a character's row in
  `characters`, keyed by its name (`TEXT PRIMARY KEY COLLATE NOCASE`, one character an
  account, the account's name); no number. The wire needs a small one: a new column
  `id INTEGER` (schema 10, auto-migration with its `.bak` as schema 9), given once from a
  counter in `meta` and never used again, sent as a `u32`.
- *Before a character is loaded* a player is in the link's presence (joined, its name,
  lost and back), but its look and movement go to nobody before its log-in and its
  character (`gate`, `Session::admit`): nothing of it is drawn. Those presence events
  would carry no public id (the others are told of a player once it is let in, with its
  id); the joining player's own game knows itself by its session until then.
- *One character never twice in the world*: an account is held by one session from its
  password's check until that session closes (`Sessions::reserve`), and a character is
  its account's, so a second log-in is refused ("that account is playing already"); a
  public id from the character is unique among the players in the world.
- *Netbots* log in to accounts of their own (`NetBotN`) and are kept characters like any
  player: each gets its id the same way; `netbot` reads the id where it reads the slot.
- *The player limit* is already a `server.toml` setting (`max-players`, the owner's 150);
  the cap of 250 is the link's `u8` slots (`MAX_GUESTS`). Past 250 needs the link's
  address widened too: a separate change, not needed for 150.
- Golden bytes of every message that names a player (state, hits, wagers, chat, notices,
  presence) rewritten on purpose; tests; A/B with 30 bots.

**Build speed** (`30c679e9f`, merged on the owner's word): `release-quick` builds
nvforever, nvf-play, nvf-net and nvf-store at opt-level 1. The one full rebuild after it:
686 s. Its cost, the same commit both ways, two headless servers side by side with 30
netbots each, `NVF_SERVER_HZ=0`: frame mean 6.17 ms (opt-level 3) and 6.48 ms (1), +5 %;
idle 5.76 and 6.02 ms; memory the same. The test builds for players are `release-quick`,
so they carry that 5 %. A client's frame rate was not measured.

**Found on the way** (`883724b68`): parts 1 and 3 had the checks', hits', authority's,
needs' and accounts' log lines name the session where they said `player N` (the slot + 1);
the smoke scenario `online-netbot-actions` reads `authority: player N is in ...: a door`.
They say what they said before.

**Checked**: clippy after each part; the tests of the changed modules (87); `smoke verify`
and the five online scenarios; a real headless client with a kept character across a
server restart: it asked for its character again and kept every count (the Stimpak it
used, 93 to 92; the database the same, worn marks as worn).

### 26.57 Player ids, the rest of step A and step B: a public id on the wire (2026-12-09)

Branch `online/player-ids-1` (from `online/p1-server` at `2c3e8e1bd`). Protocol 183,
database schema 10.

**Step A, the rest** (`e14f05d04`, `e7501995c`, `9e0142f56`): everything §26.56 left keyed
by the slot is now keyed by the session: `characters::Kept` (the kept character, saves
due, returns, intents, shots, crimes, XP...), the operations' `Holder::Player`, stakes,
trades, the shared stash, lives; the replication stream and its queues, prediction and the
physics' remote bodies, areas, doors, talk and progress. A slot is turned into its session
in one place (`Sessions::current`, `Peers::of`/`stand_in` on the server).

**Step B, the public id.**

- *The database* (schema 10, `344e472db`): `characters.id INTEGER`, unique
  (`characters_by_id`), given from the counter `meta.next-character-id` and never given
  again, a deleted character's neither. A lookup of a character not kept yet reserves one
  (`Lookup { row, id }`), its first save keeps it; a kept character keeps its own over
  every save. A schema 9 file is migrated on open with its `.bak-<date>` beside: its
  characters take their row order as ids, the counter goes on past them.
- *The sessions*: `CharacterId` carries the public id; `Sessions::public`, `by_public`;
  `character_loaded` refuses a public id another live session holds (one character never
  twice in the world; its account is held already, this is the last word).
- *The wire* (`f9e7a086a`): `PlayerId = u32`. The link still addresses a guest by its slot
  (`u8`) and a server keeps it by its `SessionId`; what names a player to the others
  names it by its public id: `Names` (with `you`, the guest's own id), `State`, `Look`,
  `Table`, `Anim`, `Progress`, `Revive`, `Bye`, the wagers' `with`, the hits on a player
  (target `u32::MAX` and the id), the social `Blows` and `DuelOver`, the minigames' blobs
  (darts, pool, poker, blackjack, roulette, slots, caravan, arm wrestling, drinking,
  stakes). A player whose character is not loaded is on nobody's list and its moves go to
  nobody (its id is 0 until then). A kill or hit credit goes to its player only.
- *The client* keeps its peers by public id and draws each as a local puppet
  (`PUPPET_REF` + a number given in turn over 1..=254, `Peers::at`); `Session::me()` is
  its own public id. The server's status line gained `pid`.

Changed golden packets (55 samples, 35 changed, rewritten on purpose with
`NVF_GOLDEN_WRITE=1`): `Names` (24 → 37 bytes, `you` and u32 ids), `Look`, `Revive`
(`target`, `by`), the three `Table`, two `Anim`, every `Progress` (23 samples), the three
`State` and `Bye` (+3 bytes each: the id is a `u32`).

**Stays on the slot, and why**: the link's own addressing (a guest's packets come from
its slot: `Inputs`, `Reliable`, `Hit`, `Unlocked`, `Door`, `Campfire`, lanes, stalls and
overflows) and the server's `Peers` keys (slots, behind `SessionId`); the server's log
lines `player N` (the smoke scenarios read them); an NPC's line (`LineView`) still names a
listener by slot: a guest shows another player's as "another player" (cosmetic).

**The cap of 250** is not touched. Past it needs: the link's slot widened from `u8`
(`ConnectionId`, `SessionId`'s slot, `Peer::id`, `MAX_GUESTS`, the lanes and the
handshake), the guests' events by slot, and a client drawing at most 254 other players at
once (`PUPPET_REF` + a `u8`).

**Bug fixes on the way** (in the commits above, found by the tests): a guest dropped the
host's own `Names` and `State` entries (id 0); the Pip-Boy radio key of another player
was its id under 256 (now its low 20 bits).

**Checked**: clippy in both workspaces; the targeted tests (nvf-net 103, nvf-store 26,
nvf-play 177, nvforever 187, fnv-game 30), new: a slot taken again names nobody by the old
id, one character never twice, a hit on a player by id, a public id given once and kept
over saves, reopening and deletion, migration 9 → 10, a schema 5 file; `smoke verify`
and the five online scenarios PASS. Live, netbots: Bea1 (id 2) trades with Ana1 and
leaves; Dan1 takes its slot 2 (id 4); Ana1's hit on id 2 is dropped ("no such player
here"), Dan1 is not hit; Bea1 comes back in slot 4 with id 2; a stake naming it while
gone goes to nobody. A real headless client on a schema 9 copy (the `.bak` written, Probe
given id 6): items kept across a server restart (a Stimpak used, 93 → 92) and a 15 s
freeze (lost, reconnected), two netbots seen with name tags.

**A/B**, 30 netbots each, two headless servers side by side (`NVF_SERVER_HZ=0`,
release-quick both, `2c3e8e1bd` against this), two runs with the ports swapped: frame
mean 12.19 / 12.94 ms and 11.80 / 12.00 ms (median 11.9 / 12.0 and 11.9 / 12.2), sent
1733 / 1788 and 1728 / 1777 KB/s (+3 %: a `u32` id where a `u8` was), heard +1 %, memory
the same.

**For the owner in the game** (no window here): two real players, one leaves and a third
joins in its slot: the name tag, health bar and chat name are the new player's; a trade
and a duel with the one who left don't reach the newcomer; a minigame table (caravan,
poker) with two players shows both seats right.

### 26.58 Stage 9: co-op becomes online everywhere, one-shot migrations, TOML settings (2026-12-09)

Branch `online/stage9-0` (from `online/p1-server` at `d9903cf47`). Protocol 184, magic
`NVFO`, database schema 11, save container 2. The owner asked for one release that ends
the old name in client, server, launcher and tools, converts old installs once, and moves
the server's settings to TOML; git history and published builds are not rewritten.

**The names** (old → new; how an old install is converted):

| Old | New | Conversion |
|---|---|---|
| save key `coop`, `coop_map_head` (header and body), container 1 | `online`, `online_map_head`, container 2 | `fnv_save::rename_migration`, at start: each save converted on the serde tree (unknown fields kept), read back and compared, the old file kept in `saves/before-online-rename/` |
| world snapshots in the database | the same, container 2 | schema 11 (`nvf-store`, `rename_world`), in the migration's transaction; the file's `.bak-<date>` beside it |
| `coop-token.txt` | `online-token.txt` | renamed in the home at start |
| INI `PipBoyLiveInCoop` | `PipBoyLiveOnline` | rewritten in NVForever.ini, `NVForever.ini.before-online-rename` kept |
| `coop-assets/` | `online-assets/` | moved beside the exe at start (removed when the new one is there) |
| `NVF_COOP_*` | `NVF_ONLINE_*` | none: test aids, set by hand |
| `--coop-base` | `--remote-player-base` | none: no old alias |
| `fnvtool coop quests` | `fnvtool online quests`; `fnvtool online migrate <home>` | the command runs the home's migration by hand |
| `fnv.coop.online-quests/1` | `fnv.online.quests/1` | none: written anew |
| perks `NVFCoopHealingHands`, `NVFCoopQuackSurgeon` | `NVFOnline...` | none: kept by form id |
| `nvforever-coop.exe`, `<home> Co-op` | `nvforever-online.exe`, `<home> Online` | the launcher (`tidy_old_online`), at start: the old home moved whole when no new one exists; with both there an empty old one is removed, one still holding files kept and named in the window; nothing deleted or overwritten. The old exe is never deleted (no hash list to check the new one against): the log says it is no longer used |
| firewall rule `NVForever Co-Op` | `NVForever Online` | only when the player presses the launcher's firewall button, as before: one elevated script (Windows' own UAC prompt) removes the rules of exactly these two names and adds the new; a refused prompt changes nothing and the status line says the rule is missing |
| magic `NVCO`, protocol 183 | `NVFO`, 184 | none: another build's packets are counted (`GuardCounts::other_builds`) and logged, never answered |
| `server.ini`, `events.txt`, `loot.txt`, `vendors.txt` | `server.toml`, `events.toml`, `loot.toml`, `vendors.toml` | `config_migration`, at the server's start or when a file is named: values and comments kept, the paths it names moved to `.toml`, the result read back and compared, the old file renamed to a free `.bak` name (never deleted), an existing `.toml` never overwritten, a failed conversion changes nothing; only beside the file named |

No `serde(alias)` and no old command-line name stays in the runtime: an old save is read
only after the migration converted it (`SaveError::Unmigrated` otherwise).

**What a player sees**: nothing to do. The first start of the new build converts the
home (a line in the log for each file); an old server or client is not compatible (an old
client's packets are dropped; a new client that a server never answers says the server is
off, out of reach or of another version).

**What a server's owner sees**: the first start converts `server.ini` (and the files it
names) to TOML beside it, the old ones kept as `.bak`; the server window opens
`server.toml`. TOML: text in quotes (`'...'` keeps backslashes), lists in `[ ]`.

**The check** (`tools/terms`, in CI on every pull request, a `[[check]]` on any change):
the old words in a tracked file's name or lines fail unless its allowlist names the place
and why (third-party sources, dated history: `docs/handoff/`, this file's §20-26, the
parity runs' names `slots-coop-...`; the migrations' own lines).

**Checked** (2026-12-09, release-quick): on copies of the owner's `home-server`
(schema 9, saves of container 1), `server.ini` (with `server/*.txt`) and `home-player`
(`coop-token.txt`, `PipBoyLiveInCoop`): the first start converted `server.ini` and the
three data files to TOML (`.bak` beside each), the two world saves (old copies in
`before-online-rename/`), the database 9 → 11 (its two world snapshots converted); the
characters, accounts and items the same after as before (2262 item rows, 180010 in all,
the same hash of every row); two netbots joined, a headless client was welcomed (its home
converted: `online-token.txt`); a second start read the TOML, and the server named by
`server.toml` too; a bot of the build before (protocol 183) got no answer and the server
logged it. `fnvtool online migrate` converts a home once (a second run finds nothing).
Found and fixed on the way: a database already migrated the same day got no copy before
stage 9's change (`.bak-<date>` was there): every schema change now keeps a copy of its
own (`-2`, `-3`...). Smoke: the five online scenarios, save-load and save-write pass;
photo-mode-online-hold fails as it did before the rename (photo mode never opens in that
run). Not checked live: a player logging in to an account with the renamed token (needs
the player's password).

### 26.59 The bank, stages B0 and B1: caps kept by the server, its terminals (2026-12-09)

Branch `online/bank-0` (from `online/p1-server` at `ce1122d02`). Protocol 185, database
schema 12. The owner's design "Банковская система онлайн" (stages B0-B4); B0 (the accounts
and their operations) and B1 (deposits and withdrawals at the bank's terminals) are built,
transfers, a vault and interest are not (B2-B4).

**The account** is the character's (its public id, §26.57): one caps balance for every
terminal. It is a holder of the server's operations (`Holder::Bank`, `server::ops`): its
caps are rows of `items` (owner kind `bank`, owner the character's id), every account read
into the server's memory at start (`server::bank::Banks`), so an account is there with its
player away. Its rules are `fnv_game::online::bank`'s (pure, with tests): a fee in hundredths
of a percent rounded half up, at least `fee-min` caps when above 0; a deposit takes
`amount` from the pocket and gives `amount - fee`; a withdrawal takes `amount + fee` from the
account and gives `amount`; nothing above `max-balance` (and no pocket above the game's
counter); no interest.

**An operation** (a deposit, a withdrawal, an admin's give or take) is one of the server's
(`server::bank::bank_op`): the player's caps and the account's checked as one and changed
in one call, kept with its line in `operations` and the account's journal lines
(`bank_ledger`: account, change, balance after, kind, other side, detail) in one
transaction (`nvf_store::Store::commit`; a journal line is written only by the operation's
first commit, so a retry never doubles it). A crash before the commit keeps neither side,
after it both. The player's answer (its page) goes only once the database keeps it. A
player's command carries its own number: heard again, it is answered as the first and not
made again (`terminals: X's bank #n heard again`). A frozen account (`bank freeze`, table
`bank_frozen`, kept) takes only an admin's operations.

**Settings**: `[bank]` in server.toml (`server::bank::KEYS`; not options: an old file
without it gets the defaults): `name` ("Mojave Credit Union"), `deposit-fee` 0,
`withdraw-fee` 2, `transfer-fee` 2 (percent), `fee-min` 1, `max-balance` 1000000000,
`no-combat` true, `terminal-base` (`bank place`'s terminal: `DefaultDeskTerminalUnlocked`,
the game's unlocked desk terminal, 0x000E810B [observed: `fnvtool esm inventory`]),
`terminals` (references of the world that are bank terminals).

**Console** (`help`): `bank <player>` (balance and last lines; a player on the server, a
kept character's name or `#<id>`), `bank log <player> [N]` (from the database), `bank
give|take <player> <caps> [reason]` (kind `bank:admin`, the reason in the journal),
`bank freeze|unfreeze <player> [reason]` (audited), `bank check` (each account's rows
against its journal's sum and the server's memory), `bank stats` (settings, accounts,
caps, fees of the last 24 h), `bank place <player> [base]` (a terminal 120 units in
front of the player, facing it; a run-time reference kept by `placed`, whose rows now
take terminals as well as containers, and named in the meta `bank-terminals`; a number
moved at a restore moves with it), `bank remove <reference>|<player>`, `bank terminals`.

**The terminals** (`online::terminals`, `nvf_play::terminal::remote`): after log-in each
player is told the server's terminals (`repl::Term::Remote`, again when the list changes).
Activating one opens neither its menu nor hacking: the screen says CONNECTING... and asks
the server (`Term::Open`); the server's pages (`Term::Page`: header, body, rows with
whether each can be chosen, the result line, a note, an amount to type) are drawn as a
terminal's menu (same font, cursor, keys, sounds; Tab or Backspace ask the server's page
before, Esc leaves; a page that asks for an amount takes digits). The game sends only the
row chosen or the amount, with the page's number (a stale page's choice is not taken: the
page again). The server checks every command: one of its terminals, standing, the player
logged in with its character and stand-in, within `remote_talk::REACH` (600) in the same
space, not in combat (`no-combat`), not sooner than 120 ms after its last. Pages: the main
one (the account, its balance, the caps held; Deposit, Withdraw, Statement, Exit), a
deposit's and a withdrawal's (10, 100, 500, 1000 as far as possible, All, Other amount;
the fee shown), the statement (the last 10 lines as a note), an amount to type. A page
numbered 0 closes the screen.

**Texts, in each player's language** (`server::lang`, the owner's ask of 2026-12-09): every
word a server's page shows is a key (`bank.deposited = "Deposited {credit}. Balance:
{balance}."`, named places) in `<server.toml's folder>/server/lang/<language>.toml`. The
build ships `en.toml` and `ru.toml` (tools/online/lang; NVForever's own words, none from the
original game) and writes them there at the server's start when absent; a file there is
never overwritten (the owner's edits stay), a key it lacks comes from the build's copy of
that language, then from English, then the key itself (the log warns once a key). A
player's game says its language with its log-in (`repl::Account::LogIn`/`Register`'s
`lang`, the game's `fnv_util::words::language`, protocol 185); the server keeps it by
session and writes each page in it. The console's `lang reload` reads the files again. Not
bank-only: a later server page (houses, scripts) takes its keys from the same files. The
client's own words before the server answers (CONNECTING...) are the game's translations
(`lang/ru.toml`). Without a server.toml the build's own copies serve (smoke, netbots;
`NVF_NETBOT_LANG` sets a bot's language).

**Netbot** `bank <terminal> open|close|back|row <n>|amount <n>` (`$terminal`: the first of
the server's terminals heard); smoke scenario `online-bank` (tools/smoke/fixtures/netbot-bank.txt).

### 26.60 After the architecture review: the A/B, the duel cut, host vestiges, state split (1), story facts, the roulette wheel on the server (2026-12-09)

(§26.59 is the bank's, on its own branch.)

**The A/B** (22df039a4, before the refactor, against ce1122d02, both `--release`, two
servers side by side, 30 netbots each of its own build, uptime 90–210 s):

| | tick 60 before | tick 60 after | HZ=0 before | HZ=0 after |
|---|---|---|---|---|
| frames a second | 37.1 | 36.2 | 87 | 93 |
| CPU of one core | 59 % | 60 % | 15 % | 16 % |
| CPU a frame | 15.9 ms | 16.5 ms | 1.71 ms | 1.73 ms |
| sent | 1586 KB/s | 1614 KB/s | 1846 KB/s | 1876 KB/s |
| memory | 1698 MB | 1698 MB | 1712 MB | 1694 MB |

The refactor neither gained nor lost: the differences are within the run's noise.
`frame_ms` is the mean `Time::delta`, the time from frame to frame with the runner's sleep
in it: while the server keeps up it is the tick's period (33.3 ms at 30), never the work.
At tick 60 with 30 bots the server makes ~37 frames, ~27 ms each, of which ~16 ms are CPU.
NVF-STATUS now has `work_ms`: First to Last of a frame, without the sleep. [hypothesis,
not profiled] at tick 60 the CPU a frame is ten times HZ=0's: something that runs by real
time (fixed steps catching up) does the extra work; to look at when performance is back.

**The duel is gone** (owner: cut, not moved): the interaction wheel has two halves (trade,
caravan); the duel's prompts, aids, throws and hit spares went with it (knockdown throws
stay, `knockdown_falls`). Its social codes now read as nothing; no protocol change.

**Host vestiges**: `net::NOBODY` (0) names the server's own messages; a client keeps the
server's state and name (`server_more`, `server_name`) instead of a peer of id 0, so no
SERVER-flag filters are left in the players list, the map, the social mates, the
visibility check and the respawn target; `ClientReplication` lost `host`/`host_place`; the
client's syncing waits for no host. `nvf_play::online::SERVER` is the same id for the
minigames; arm wrestling and the drinking contest have no `HOST` left.

**OnlineState split, part 1**: chat (`Chats`), the game master (`Gms`), safe zones
(`Zones`) and campfires (`Shared`) are their own resources; replication fills their
inboxes. Left in `OnlineState`: the link, peers, the server's state, lobby/join fields,
doors, progress, stash, plugin sync, prediction, talk, replication queues, the end.

**Story facts** (`server::revisions`, `Seen`): every round of `world_respawn` (2 s) the
server compares doors (open or shut, of the references that changed and have no
teleport), quests (stages done, running/completed/failed) and, every 30 s, quest script
variables with what it kept, and keeps what changed as facts (`open`, `stage`, `quest`,
`qvar`). They are put back over the snapshot at the start, as the clocks' are; a stage
put back is marked done without running its result script. A crash now loses at most
those 2 s (30 s of script variables) instead of up to the snapshot's 5 minutes.

**Minigames on the server, first table**: the roulette wheel. Once everyone at a wheel is
done betting, its owner asks the server for the spin (`RouletteAction::Spin`, its bets
with it); the server rolls the pocket, answers (`Roll`) and keeps what each player's bets
bring back (the others' bets read from their views); `wagers` pays exactly that, no longer
up to 36 times the stake (the bet back when the server spun none). Unanswered for 4 s, the
players bet again. Arm wrestling between two players is the server's match again (since
phase G each game ran its own); a player alone runs its own NPC bouts (the server has no
player in the saloon to seat the opponent). The drinking contest is decided by the lowest
id's game near the bottle (it runs on that game's screen). Blackjack's cards, poker,
darts, pool, fillet and caravan are still the client's within `wagers`' limits: next.
(The owner asked to cut arm wrestling and the drinking contest too, then kept them.)

### 26.61 A headless server keeps no mesh data (2026-12-09)

Branch `online/no-render-0` (from `online/p1-server` ce1122d02). No protocol, database or
save change; a game that draws is unchanged (the new system is added to a headless game
only).

**What was left from §26.55** [observed in the code]: every shape's mesh was still built
and added to `Assets<Mesh>`. A game that draws sends a mesh made for the GPU alone
(`RenderAssetUsages::RENDER_WORLD`: the models' shapes, the actors' parts, terrain, trees)
to the GPU at the end of the frame and keeps in the main world only its box
(`final_aabb`) and a skinned mesh's joint boxes (`bevy_mesh` `Mesh::take_gpu_data`, run by
the render world's extraction) [documented: bevy_mesh 0.20.1 source]. A headless game has
no render world (`RenderPlugin` with no backend adds no `RenderApp`), so nothing took the
data: every mesh kept its vertices and triangles in memory for as long as its model was
cached.

**What changed** (`headless_draw::release_mesh_data`, `Last`, headless only): on each
mesh `Added`/`Modified` event the server does what the extraction does: the data is taken
out and dropped, the box stays. A mesh the main world reads (`MAIN_WORLD`: vertex morphs,
a skinned copy's source, the sky's dome) is left whole, as a drawn game leaves it, so no
code reads less on the server than it reads on a client. Bounds still come from
`calculate_bounds` (it reads `final_aabb`), so `strip` and the actors' hit volumes see the
same boxes. Materials stay: a few KB each, no textures (one white pixel each since P8),
and gameplay code (fades, glow tracks) writes into them.

**Measured** (release-quick, a copy of the same database and the owner's server.toml,
before = ce1122d02 from the test folder and after side by side, 144 Hz, 30 netbots each
from 60 s to 180 s; the machine was busy with other sessions' builds, so frame times and
start times are noise and are not compared):

| | before | after |
| --- | --- | --- |
| mesh data dropped | 0 | 1,130 meshes, 60 MB |
| idle memory (world loaded) | 1,502 MB | 1,454 MB |
| 30 netbots, memory | 1,653-1,670 MB | 1,593-1,614 MB |
| after they settle | 1,565 MB | 1,510 MB |
| netbots | 30 of 30 joined, ~47,200 events each | the same |

**What the 1.5 GB is** [observed: the NVF-STATUS memory line]: about 1,270 MB is already
held two to four seconds after start, before the first cell is loaded. So most of a
server's memory is the loaded game data (the plugins' records, scripts, navmeshes,
collision, animation) and the simulation, not anything drawn; the render assets were about
50 MB of it. Making the server smaller from here means measuring that data's parts first.

**Checked**: the test `a_gpu_only_meshs_data_goes_its_box_stays` (written, not run: the
owner asked for no engine test runs); clippy; the side-by-side run above (no panic, the
same three ERROR lines in both, both saved and stopped at 220 s).

### 26.62 The three branches of 2026-12-09 merged into `online/p1-server` (2026-12-09)

`online/p1-server` now holds the bank (`online/bank-0`, §26.59, protocol 185, schema 12),
the work after the review (`online/after-review-0`, §26.60) and the headless server
without mesh data (`online/no-render-0`, first written as a second §26.59, now §26.61;
its two code notes point at §26.61). `online/server-lean-0` stays out: it was the
unfinished first try that `online/server-lean-1` (merged long ago) replaced.

What the merge had to decide, where the bank and the review changed the same lines:

- The review took the chat, the game master, the safe zones and the campfires out of
  `OnlineState` (the chat and the game master's messages go to their own inboxes,
  `talk.0`, `talk.1`); the bank added its terminals and each session's language there.
  `OnlineState` keeps the bank's `terminals` and `langs` and none of the moved four.
- The replication inbox keeps the bank's `term_in` and not `chat_in`/`gm_in` (the review
  removed them); a game master's message goes to `talk.1` as the review has it, a
  terminal's to `term_in`.
- A session's release (`server/sessions.rs`) forgets its terminals and its language
  explicitly; the chat's, the game master's, the zones' and the campfires' share go by
  themselves, as §26.60 says.

**Checked**: clippy (`nvforever`, `nvf-play`, `nvf-net`, `nvf-store`, `--all-targets
-D warnings`) only; no build, tests or live check (the owner asked to merge and push now).

### 26.63 Lua on the server: the owner's scripts, run by the server only (2026-12-09)

The design (owner-approved, 2026-12-09): an online server runs its owner's scripts in
Luau, embedded by `mlua` (the `luau` feature: Luau's own sandbox, its interrupt and memory
limit; no C library on the players' side). The players' games get no script and run none;
the protocol carries no code. A script acts only by asking for an action that the server
makes through its own paths. The owner's answers to the design's questions: only the
owner and the admins write scripts, but each package still names its permissions; Luau;
native now (no WASM); the first scripts are a daily reward, `/online` and a PvP arena;
`events.toml`, `loot.toml` and `vendors.toml` stay; a reload is a console command (a
watcher later); the bank's Lua API comes later.

**The host** (`engine/nvf-lua`, no Bevy): a package is a folder of the scripts' folder
(server.toml `scripts`), its `main.luau` and `package.toml` (`enabled`, `permissions`,
`[config]`), its own Lua state, globals and memory limit. The sandbox: `io`, `os`, `debug`,
`loadstring`, `getfenv`, `setfenv` are not there; `require` loads only the package's own
files; `print` goes to the log. Limits (server.toml `lua-budget-ms` 2, `lua-call-ms` 50,
`lua-hook-ms` 5, `lua-memory-mb` 64): a call past its time is cut by Luau's interrupt;
events wait for the next frame once the frame's budget is spent; three failures (errors or
cuts) in a minute turn a package off and tell the admins (console and chat). A reload
reads the package again and keeps the old one when the new one fails. The API (types in
`tools/online/scripts/nvf.d.luau`, the owners' README beside it): events (`nvf.on`, 22 of
them plus `ui`), hooks (`nvf.hook`: `chat_filter`, `can_login`, `can_damage`, `damage`,
`xp_reward`, `barter_price`, `can_take`, each package asked in turn with the value the one
before gave), commands, timers (`after`, `every`, `at` a game hour), players (a handle by
session: a player who left answers `nil` with a warning), the world, the chat, the
events, a key-value store kept in the database (schema 13, `script_kv`, by package; JSON
values of at most 64 KB), quest rules, windows. Permissions: `chat`, `players.write`,
`items`, `world.write`, `world.console`, `quests`, `hooks`; an action without its
permission is an error at its call. 12 unit tests (actions, permissions, a cut endless
loop turning its package off, the sandbox, hooks in turn, commands and the store across a
reload, a failed reload, timers, stale handles, windows and quest rules, the memory limit,
the examples).

**On the server** (`online/server/scripting.rs`, a non-`Send` resource, after `Simulate`,
before `Commit`): started once the database is read and the world is up; joins, readiness,
leaving, cells, levels and XP are read off the server's own tables; other systems note
their events in a queue (`scripting::emit`: chat lines, commands, kills, deaths and
respawns, item operations, the events' doors, the respawn's objects, quest starts, window
buttons). The view the scripts read (players with level, XP, health, cell, place,
inventory by Editor ID; the events' states; the game hour) is made when a script will run.
The actions are made the way the operator's own are: items through the operations
(`server::ops`, kind `script:<package>`, in the journal and the database), a kick through
the sessions, a teleport through `life` with the authority's expected arrival, chat lines
and notices their own way, everything else (heal, kill, actor values, spawns, locks, a
quest's start and stage) as console lines on the server's game. The hooks are asked in
the middle of their systems: the chat (`chat_filter`, then the `chat` event; `/name` runs
a script's command, an admin's only for admins), the accounts (`can_login`), a player's hit
on a player (`can_damage`, `damage`: after the safe zones, so only with `pvp = 'on'`;
`damage` gets the damage after the victim's armour and gives what the victim takes, §26.75),
the progression (`xp_reward` on a kill's and an event reward's XP: the character and the
player's screen get the same number; the `kill` event), the barter (`barter_price` when the
barter opens, on the price of a unit of value; the factor kept for that player and merchant
so the server's check of the barter uses the same prices), the shared containers
(`can_take`).

**Quests**: quests stay GECK quests; `nvf.quests.rule(edid, {cooldown, per, min_players,
message})` sets a rule on the server's game (`fnv_game::quest_rules`): `start_quest` and
`set_stage` of a quest held by its rule do nothing (the log says `online_quest_rule`), the
player is told why, the start's time is kept in the store (package `_quests`) so a restart
keeps the cooldown.

**Windows** (protocol 186, reliable item kind 15 `WINDOW`, on the operations' lane): the
server sends a window's content (title, text, a list, buttons, an input line), the
player's game draws it with its own widgets (`nvf_play::script_window`: Up/Down a line,
Left/Right a button, Enter, Escape closes as `close`; the keyboard held while it is up) and
sends back the press; the package that showed it hears it (the window's own `on`, else
`ui` listeners).

**The console**: `lua` (each package: on or off, time, memory, calls, errors, cuts,
commands), `lua reload [<package>|all]`, `lua off <package>`, `lua run <package> <code>`,
a script's command by its name; `help` lists the scripts' commands; `NVF-STATUS` has
`lua_ms` (the most and the average a frame in the last second). `stop` and `restart` let
the scripts hear `server_stop`/`server_restart` in the same frame and their store's writes
go to the database before the server quits.

**Examples** (`tools/online/scripts`): `daily-reward` (caps and an item once every 20 h of
real time, by character, kept in the store; `/daily`), `online` (`/online` in a window),
`arena` (players hurt one another only in the arena's cell, set in its `package.toml`; a
win pays caps; `/arena top`, `join`, admins' `open`/`close`).

**Checked** (2026-12-09, release-quick): clippy on every crate touched; nvf-lua's 12 tests;
the windows' round trip and golden packets. Live, on a copy of the owner's test server
(its server.toml and database, schema 12 → 13, the bank B2 merged): the three examples
loaded; two netbots got the daily reward at once and a second `/daily` was refused with
the time left; `/online` and `/arena top` from the chat; a bot's punch on the other
refused by the arena's hook outside the arena; the console's `lua` (each package's calls
and memory, 574-636 KB), `online`, `lua reload online`, `lua run online return
nvf.players.count()` (2), `lua off arena`, `lua reload arena`; `lua_ms` at most 0.15 ms a
frame. A headless player's game: a new account and character, the reward, `/online`
opened its window ("1 lines, 1 buttons") and the window's `close` pressed went back to the
server. Smoke `online-lua-scripts` (fixture `tools/smoke/fixtures/netbot-lua.txt`) passes.

Merged with the bank (§26.59): `script_kv` is schema 13 after the bank's 12, the windows'
kind 15 and protocol 186 after the bank's terminal kind 14 and 185.

### 26.64 The bank, stage B2: transfers between players (2026-12-09)

(Written on `online/bank-1` as a second §26.61; its code notes on `/pay` still say §26.61.)

Branch `online/bank-1` (from `online/bank-0`). (§26.60 is the after-review work on its own
branch.) No protocol or schema change: protocol 185 and schema 12 carry it.

**A transfer** is one operation of the server's (`server::bank::bank_op_also`,
`Kind::Transfer`): the sender's account gives `amount + fee`, the recipient's account takes
`amount`, the fee leaves the game; one plan, one transaction with three journal lines
(`transfer-out` and `fee` on the sender's, `transfer-in` on the recipient's, each naming the
other side as `#<id> <name>`). The recipient need not be on the server: every account is in
the server's memory. The sender's answer and the recipient's notice (in each one's language)
go only once the database keeps it (`ops::Command::also`), and a copy of the command heard
again is answered as the first, with no second notice. Refused: to its own account, to no
kept character's or a frozen account, more than the account holds with its fee, more than
the recipient's ceiling, a frozen sender. Fee: `[bank] transfer-fee` (2%, at least
`fee-min` 1). A free transfer between one player's own characters is not built: an account
has one character today.

**At a terminal**: the main page has Transfer caps (rows: Deposit, Withdraw, Transfer,
Statement, Exit). Its page lists the players on the server and the account's last 5
recipients (kept in memory, read back from the journal at start), at most 10; then the
amounts (10, 100, 500, 1000 as far as possible, All, Other amount) and a page that shows
the amount, its fee and the total taken before Confirm. No name is typed at a terminal
(it types only numbers): a recipient not listed is reached with `/pay`.

**`/pay <name> <caps>`** in the chat (any player; not sent to the chat): the name is a
player on the server or any kept character's; only within reach of one of the bank's
terminals unless `[bank] pay-anywhere = true`; not in combat (`no-combat`). Its answer and
refusals are notices.

**Limits and alerts** (`[bank]`): `daily-transfer-limit` (caps one account may send in 24
hours, 0 none; counted from the journal after a restart), `alert-over` (a transfer of that
many caps or more is a warning `bank: ALERT: ...` in the log and the window, 10000 by
default), and more than 20 transfers from one account in an hour is one too.

**Texts**: `bank.menu-transfer`, `bank.confirm-*`, `bank.sent`, `bank.paid`,
`bank.received`, `bank.refused-limit` and the others in `server/lang/en.toml` and `ru.toml`.

**Netbot and smoke**: `waitchat` hears notices too (a console's `say`, the bank's);
`online-bank` runs two bots: Tester1 deposits, withdraws, transfers 10 to Tester2 at the
terminal and 5 with `/pay`, a `/pay` to itself is refused, Tester2 hears both notices.
### 26.65 What lies near: containers and bodies told to the players, "[Empty]" by the server, Quick Loot on a server (2026-12-09)

Branch `online/container-sync-0` (from `online/p1-server` ffa96c894). Protocol **187**
(186 is the Lua windows' branch, `online/lua-0`, §26.63); no database or save change.

**The owner's complaint** (2026-12-09): a container's loot did not change for the others
as a player took from it, which Quick Loot needs; and the crosshair's "[Empty]" was often
wrong (said empty, held loot, and the other way round).

**Why** [observed in the code]:
- The prompt's "[Empty]" (`nvf_play::activate::holds_nothing`) read the player's own
  game's world, every frame. A container no one had opened there was rolled by that game
  itself, from the leveled lists with its own dice: not the server's roll.
- The server sent a container's contents (`Stash::View`) only to the players with its
  menu open (`stash`'s watchers). The others never heard a take, an event's loot preset
  (§26.33), a respawn (§26.28), a restock or the contents the database gave back after a
  restart. A container opened once kept, in that game, the contents it had then.
- Quick Loot was off on a server: its moves were never told (§26.6).
- For comparison the owner pointed at FOnline (`cvet/fonline`, MIT, read for its design
  only, no code taken): its server owns every item from the map's making, sends a map's
  containers without what they hold, and sends their contents only when one is opened, and
  then again only to the player who moved something. It has no "[Empty]" and no Quick Loot.

**Built** [design]:
- **The server tells each player what lies near it** (`stash::glance_server`): every
  250 ms it looks round each player in play: the placed containers (`REFR` of a `CONT`
  base, not a merchant's) of its cell, and in an exterior of the 3x3 cells round it, the
  bodies lying there (placed NPCs and creatures dead; a run-time actor's number is not one
  the games share, a player's stand-in is never looked in) and the containers the server
  made there (players' bodies, placed boxes, §26.46: the games make them under its numbers). One never opened is rolled on the
  server as opening it would. Each one whose contents the player was not told as they are
  now (a hash, kept by session) goes to it as `Stash::Glance` (the pages of a view, kind
  8 of the stash's items, on the operations lane): at most 24 a look round, and only
  while that player's operations lane holds at most 512 items, so a crowded cell never
  sends it away (§26.52). A container the server holds locked is not told of (as its menu
  is not shown, §26.20), nor one an operation changed that the database does not have yet
  (its view waits too, §26.55). So a change by anyone or anything (a take, a script's
  AddItem, a preset, a reset) reaches every player near within a quarter of a second.
  Log: `stash: <name> told of N containers or bodies near it (M known)`.
- **The player's game keeps the server's contents** (`stash::share_containers_client`,
  `Stashes::server_view`): each glance, and each view of an open menu, is kept even while
  its game has no world yet, handed to nvf-play (`OnlineTrade::held`) and put in its world
  in place of its own roll (`mirror`: its stacks with extra data, worn or of a condition,
  kept as far as the server's counts go): at once, the reference under the crosshair each
  frame, and every 0.5 s each one its world holds a state of (a cell loaded again rolls
  anew). Never the container whose menu is open: the server's views keep that one and its
  moves are read off it.
- **"[Empty]" by the server** (`holds_nothing`, its `held`): on a server a container or
  body is said to be empty only when the server told of it and nothing it holds would be
  listed; one not told of yet shows no "[Empty]" (its own roll is not the truth).
- **Quick Loot on a server**: shown on a container or body the server told of (never on a
  pocket: its moves are the server's rolls, asked by the pickpocket menu). The list's
  holder (`quick_loot::shown_on`) is watched and told as an open container menu is: the
  server is sent `Open` and its views, the list's takes go as `Take` with their numbers
  (§26.46), and a take another player was first to is given back with its notice.
- netbot logs each glance (`glance of 0x… page 1/1: N stacks …`).

**Not yet** [design]: a menu that waits for the server's contents before it lists (one
opened on a container never told of, a run-time one, shows its own roll until the first
view); an ash pile's Quick Loot on a server (the server tells of the body, not the pile);
the bodies of run-time NPCs and creatures (a spawn's: their numbers differ between games).

**Checked**: clippy (`nvf-net`, `nvf-play`, `nvforever`, `--all-targets -D warnings`)
only. By the owner's rule of 2026-12-09 the build, the live check and the zip are the
batch's (`online/batch-N`). What that live check should see:
- the server log's `stash: <name> told of N containers or bodies near it` once a player
  stands in Goodsprings, and a netbot's `heard glance of 0x… page 1/1: N stacks` lines
  (smoke `online-netbot-actions`: Tester2 near Tester1's body hears it glanced again
  after Tester1's `take $body ammo 10`);
- a real client: "[Empty]" only on containers and bodies the server holds empty (none
  before the server told of it); another player's take leaves the first's crosshair and
  Quick Loot list within about a quarter of a second; Quick Loot (NVF Features) shows on a
  container and a body, its E and R takes come through, and two players taking one item:
  one gets it, the other is given it back with "taken by another player first";
- no `QueueHigh` or `Overflow` for the operations lane on entering a crowded cell.

### 26.66 An admin's XP, level and perks: on the character the server holds (2026-12-09)

The owner asked for admin commands to give a player XP and a perk. They change the
character the server holds (§26.45, stage 3), never the player's game alone, so they are
kept, audited and the player's game takes them as it takes a refused level-up's answer.

- **One way** (`characters::Kept::grant`, `Grant`): the change runs by the game's rules on
  the server's character (`on_character`, the character as the game's player): `Xp(n)`
  adds whole XP (below 0 takes them, never under what the character's level needed);
  `Level(n)` raises the XP to what level n needs (never down: its game levels up as by any
  XP, and the perks are chosen in its level-up menu, which the server judges as ever);
  `Perk(p)` one rank more (`fnv_game::perks::gain_rank`: a rank's Quest + Stage effect
  runs), refused past the perk's ranks; `Unperk(p)` every rank taken away (what a rank's
  stage did, such as Intense Training's attribute, stays). Then the character is saved
  soon (`save_soon`), the database's audit gets an `admin` line (who did it, what, the
  result), and the next frame sends the player its whole character (`CharSync`, as a
  refused progression's), whose `put_on` takes the XP, level and perks.
- **The console** (and the server window, which writes to it): `xp <player> <amount>`,
  `level <player> <level>`, `perk <player> <perk>`, `unperk <player> <perk>`, `perks
  <player>` (level, XP and the perks with their ranks as the server holds them). A perk is
  its Editor ID, a hex FormID or its shown name (any case; the start of one, when only one
  perk starts so; several: some named, give the Editor ID). Traits are perks too.
- **An admin in the game** types them in the chat: `/xp 500`, `/level 10`, `/perk
  Toughness`, `/unperk Toughness`, `/perks`, and `/give <item> [count]` too; `@<player>`
  first names another player (`/perk @Bob Toughness`), else it is the admin's own
  character. `online::chat` checks the admin and hands the line to `server::admin`
  (`from_chat`), which runs it as the console's command that frame with its answers taken
  for that admin's chat (from "Server") instead of the console; the log says `admin: <who>
  in the chat > <line>` and the character's change `by admin <who> in the chat`. `/god`
  stays the chat's own. A non-admin's `/xp` is answered "Only an admin can use commands"
  as before.
- Not done: a level taken down (it would take perks and points back), skill points given;
  the Lua API's `p:give_xp`/`p:add_perk` (online/lua-0 is not merged; both would call
  `Kept::grant`). A character kept before this build that an admin gave more perks than
  its level allows reads "suspect" when the check of §26.3 runs on it (only for characters
  first loaded by a new build; audited, never changed).

### 26.67 Floating combat text: the server's damage over what a hit struck (2026-12-09)

The owner asked for damage numbers that rise over the target of a hit, a critical's
marked ("крит"), and true: the server's, not the client's guess. (Numbered §26.65 on its
branch; §26.67 since the merge of §26.69.)

**No protocol change.** The server already tells each player the outcome of every hit
it applied for it: hit credit (`net::Progress::HitCredit`, the challenges' message,
`fnv_game::online::kills`). Its `dealt` is the health the hit took on the server's actor
(after the server's own armour step, §26.22 `RemoteHit::by_rules`, no more than the
health left: an overkill counts to the death), its `critical` the server's word (a
critical beyond what the player's chance gives lands as none, §26.22). A hit the server
refuses (`authority`, `hits`) is never applied, so it sends no credit and shows no number.

**Client** (`nvf_play::combat_text`): the guest's progress inbox (`online::progress`,
`take_inbox`) hands each of its own hit credits to `CombatText::heard`; `place` stands a
number over the actor (this screen's reference), `draw` shows it each frame over the
drawn body (90 units over the feet: the chest, under the health bar over the head,
§26.34), rising 7 % of the view's height eased out over 1.2 s, at full strength for 55 %
of that, then fading. A critical is gold, 1.4 times the size (it pops in from 1.9 over
0.15 s), stays 1.6 s and reads "Crit 84": the word is NVForever's own, translated by the
language files (`lang/*.toml`, Russian "Крит"), in English when the install's font has no
letters for it. Each number stands a little aside from the last (five places) so a burst
does not overwrite itself; at most 24 at once. Dark edges as the bars' words. Not over
menus or the Pip-Boy. Another player's credit names the server's stand-in, which this
screen draws as a puppet of its own: a target this screen does not know is taken as the
actor this player struck last (within 2 s; `HitFeedback::struck`, read before the health
bars take it). Setting `combat-text` ("Damage numbers", Online group, on at first). Log:
`combat text: <n> on <ref>[ (critical)]`.

Only the hitter sees its numbers; a game hosted by a player gives its guests the same, the
host's own hits and a game alone show none (the owner asked it for the online server).

### 26.68 A respawn comes back where it respawns; doors that open for anyone (2026-12-10)

On online/respawn-doors-0 (from p1-server ffa96c894). The owner's playtest of 2026-12-09
found three bugs (numbered §26.65 on its branch; §26.68 since the merge of §26.69).

- **A respawned player flew from where it died to its spawn point** [observed by the owner].
  Two causes, both fixed. (1) The others' screens: when a down player stood up, its puppet
  played the coop revive's get-up (`client/revive.rs`), laid over the body where it died and
  then slid over the get-up to where its player now stands: a respawn far off was a flight.
  Now a player that comes back up on an online server (nobody is revived there), or more
  than `RISE_REACH` (400 units) from where its body lay, is drawn anew standing where it is
  (`downed_body`, log `online: <name> came back elsewhere: drawn anew standing there`).
  (2) Its own game stood up before its trip: `life::lives_client` resurrected the player
  the frame `Life::SpawnAt` came, so a state of it alive where it died went out before the
  loading screen held the states back, and the next came seconds later at the spawn point;
  `Peer::pose` blended between the two, on every screen and for the server's stand-in. Now
  the player stays dead until the respawn's loading screen is up (at most 30 frames: then
  all the same), log `life: this player gets up behind the respawn's loading screen`; and
  `Peer::pose` puts a player at once where a move longer than `PLAYER_JUMP` (256 units)
  faster than `PLAYER_JUMP_SPEED` (twice `authority::MAX_SPEED`) ends, as `NpcTrack::pose`
  does for NPCs (a pull-back, a script's move) [design].
- **A locked door did not open and could be walked through** [observed by the owner]. The
  owner's server.toml says `unlock = 'doors'`: the player's game opened every locked door for
  anyone (`World::set_unlocked`, no lockpick screen, as the setting means), but the server's
  door check (`checks::door`, §26.20) did not know the setting and refused it ("locked
  here"), so the door swung back and its collision was open for a moment. Now the server's
  checks follow the same rule (`World::opens_for_anyone`, fnv-sim: every lock of that kind
  but a key-only one, level 255): `checks::door` takes the door and unlocks it in its world,
  `checks::passable` (the ways between places) counts it open, and `checks::unlock` takes an
  unlock of such a door ("open to anyone (the server's rules)"). With `unlock = 'none'` the
  lockpick screen comes as before and the server judges the pick (§26.20).
- **Sounds of the cell where the player died, heard after the respawn** [observed by the
  owner]: not reproduced. A headless player killed in Goodsprings (`run on Tester damageav
  health 5000`) and come back 110 000 units off logged its two ambient loops held behind the
  loading screen and none started again after it ("world sounds go on (0 loops)"), and no
  sound after the respawn nearer the death than 8000 units (a silent knock). The respawn now
  stands up behind its loading screen (above), as a door's trip does; whether that is all of
  it needs a windowed player's ears [hypothesis].
- **Checked** [observed, 2026-12-10]: clippy (`nvforever`, fnv-sim, `--all-targets -D
  warnings`); a release-quick build; a live run (a server with FalloutNV.esm only,
  `unlock = 'doors'`, a headless player): died at the Goodsprings mailbox, came back at a map
  marker 110 000 units off ("this player gets up behind the respawn's loading screen", the
  server's authority "the server put it there"). The run was stopped there by the owner's new
  rule (one build and live check for a batch of branches, 2026-12-09). **Left for the batch's
  live check**: a second player watching the respawn (`came back elsewhere`, no slide); a
  player opening a locked door with `unlock = 'doors'` (the server's `checks: player N opened
  door … the rules open it for anyone`, no `refused-door`), and with `unlock = 'none'` the
  lockpick screen; a windowed player dying in one village and respawning in another,
  listening for the first one's sounds.

### 26.69 Batch 1: five branches, one build, one live check (2026-12-10)

The owner's rule of 2026-12-10: each task is checked with clippy alone on its own branch;
a batch branch merges the finished ones and gets one build, one live check and one test
build for all of them. `online/batch-1` (from `online/p1-server` ffa96c894) merged, in this
order: `online/lua-0` (§26.63 Lua, §26.64 bank B2; protocol 186), `online/container-sync-0`
(§26.65, protocol 187), `online/admin-xp-0` (§26.66), the floating combat text (§26.67) and
`online/respawn-doors-0` (§26.68). Their notes were numbered 26.64, 26.66, 26.65 and 26.65 on
their branches; the merge numbered them in order and each note says so.

**What the merges decided**: `chat.rs`: `/pay` and a script's command are read first, then
an admin's line; `admin_line` takes the player's slot and answers `None` for the server's
character tools (§26.66), and its help lists the scripts' commands after
`server::admin::CHAT_HELP`; `server::admin::reply` stays visible to the scripts and writes to
the admin's chat when a chat command runs (`CAPTURE`). `tools/smoke/scenarios.toml` keeps
both new scenarios (`online-lua-scripts`, `online-admin-progress`).

**Found by the live check, fixed on the batch branch**:
- **No glance ever went out** (§26.65). The look round asked `Link::room` for room for 512
  items on the operations lane; `room` counts each at the largest item's bytes (1,100), and
  512 x 1,100 is more than the default lane's 512 KB, so the answer was always no. Now it asks
  for 352 (about three quarters of the lane), so glances go out while the lane holds under
  about a quarter. After it: "stash: BatchOne told of 9 containers or bodies near it" on
  entering Chet's store, the player's own body told of after its death, netbots "heard
  glance of 0x…" (`online-netbot-actions` now expects both).
- clippy's `wrong_self_convention` on the bank's `into_account` (fnv-game, from the bank
  B2 branch): renamed `may_credit`.

**Checked** [observed, 2026-12-10]: clippy (`nvforever`, `nvf-play`, `nvf-net`,
`nvf-store`, `nvf-lua`, `fnv-game`, `fnv-sim`, `--all-targets -D warnings`); one
release-quick build (and nvforever again after the fix); smoke `online-lua-scripts`,
`online-bank`, `online-netbot-actions` PASS; `online-admin-progress` FAIL on its
expectations only (written before any run: a netbot's character has no level the server
knows, so `perks` says `level ?`, and a bot's chat lines are inside its step lines, not lines
of their own); its commands all did what they say in its log. A live server on copies of the
owner's server.toml and database (port 27990) with a windowed player and a headless one:
- combat text: "combat text: 8 on 00104C79" in the player's log; the owner saw the numbers;
- Lua: daily-reward and online loaded (the arena off in the owner's copy), `lua`, `online`
  ("1 of 150 players online"), `lua reload online`;
- admin: `level BatchOne 5` (1,700 XP; the player's game played the level-up and held 4
  level-ups to take), `perk BatchOne Toughness`; after `restart` `perks BatchOne` still
  read 1,700 XP and Toughness 1/2; the server reads the level of a real player's
  character as unknown too (`level ?`, kept as level 0) until its game says it;
- respawn: a player killed in Chet's store (`run on BatchOne damageav health 5000`) came
  back at the Goodsprings mailbox; the other player's game logged "online: BatchOne came
  back elsewhere: drawn anew standing there";
- no `QueueHigh` or `Overflow` in any run.
- the owner, on the batch build with the test folder's `join.cmd` [observed by the owner]:
  Quick Loot works on a server; killed in Chet's store and back at the Goodsprings mailbox,
  no sound of the store after the respawn.
**Left for the owner**: a locked door with `unlock = 'doors'` (none that is not key-only was
found near Goodsprings for a check).

### 26.70 Damage numbers on players, the damage taken, and the criticals looked at (2026-12-10)

The owner's playtest of the batch build (2026-12-10): the numbers (§26.67) showed over
NPCs only, and no critical was seen.

**Why none showed over a player.** A hit on another player's stand-in is not the server
game's own hit: the game passes it on (`CombatStats::online_hits`) for that player's game
to apply, the server taking its armour step first (stage 2). So it never reached
`Game::hit`, which is where hit credit is made, and the hitting player heard nothing.
Now, where the server sends that hit to its player (`stand_ins`, the line `online: <by>
hit player <n> for <d>`), it also sends the hitting player a hit credit with the damage
after the stand-in's armour and the server's word on the critical. Protocol **188**:
`Progress::HitCredit` carries `player`, the hit player's public id (0 for an NPC); the
client stands the number over that player's puppet (its `SocialMates` entry by id), not by
guessing the last actor struck, and such a credit counts to no challenge (a hit on a
player never did). Golden packets to be written again for 188 (`NVF_GOLDEN_WRITE=1`).

**The damage taken.** Every hit on this player that the server sends (an NPC's or a
player's, `RemoteHit` on the player, `combat::remote_hits`) shows as a red "-n" over the
player's own body when that is on the screen (third person), else just under the
crosshair (60 % down the screen), a critical marked as the dealt ones are. Log: `combat
text: took <n>[ (critical)]`. The setting's note says so.

**The criticals.** The chain was read end to end and holds: the client rolls a critical by
the game's rules (`damage::hit`, Luck × the weapon's multiplier, e.g. 5 % at Luck 5 with a
9mm pistol), sends it in the hit, the server takes it while the player's criticals stay
within what that chance gives (§26.22; the first ones always), reckons the hit as a
critical, applies it, and its hit credit says critical. So a critical comes about once in
twenty hits at Luck 5; a short fight may well show none. To tell from a playtest's log,
the server now logs each critical it takes: `hits: player <n>'s critical on <ref> taken
(<p> % chance[, a sneak attack])`, next to the refusals it logged already (`refused
critical: ... more criticals than a <p> % chance gives`). A sneak attack is always a
critical.

**Checked**: clippy (`nvf-net`, `nvf-play`, `nvforever`, `--all-targets -D warnings`).
Built on its own at the owner's word (release-quick, golden packets rewritten for 188),
test build and zip e3bf0e788. Live check: a server, a windowed client (BatchTwo) and a
netbot (Tester1, a game master) that walks up to it and shoots five pistol hits, two of
them critical. The server logged `hit player 2` five times and `hits: player 3's critical
on ... taken (10.0 % chance)` twice; the client logged `combat text: took 6`, `took 6
(critical)`, `took 5`, `took 6 (critical)`, `took 5`, and its screenshot shows the red `-6`.
The other side (a windowed shooter seeing its number over a puppet) was not seen live: the
test aid's hits from a client at 631 units were refused by the server's reach check (407);
it goes through the same HitCredit path as an NPC hit, which batch 1 saw.

### 26.71 Rolled criticals back online (2026-12-10)

The owner's playtest log had about 150 hits and no critical, with Luck 7 and Finesse
(about 12 % a hit). The cause: online, V is always real-time VATS, and its
`bNoNaturalCrits` (on by default, after the mod) left the player's hits critical only
through the lock's meter. The owner chose to have the rolled criticals back online: the
hits roll by the game's rules (Luck, the weapon, perks) and the meter's armed critical
comes on top; `bNoNaturalCrits` still holds solo real-time VATS
(`nvf_play::rt_vats::publish`, docs/spec-notes/realtime-vats.md). The server already
judges a client's critical against its chance (§26.70).

**Checked** (test build 943c1aaa6): a windowed client, its character raised with the
server's `run on BatchTwo player.resurrect`, shot three spawned young bighorners with the 9mm
pistol: 24 hits went to the server, and one of them was rolled critical (`hits: player 2's
critical on 0xFF01BDA0 taken (10.0 % chance)`, 55 dealt where the plain hits dealt 23). It
landed on a bighorner the hit before had killed, so no number rose for it: a hit on a body
gets no credit back.

### 26.72 A stress test: 50 and 150 netbots in sixteen busy places (2026-12-10)

The owner asked for 50 and then 150 bots in different busy zones. **netbot** takes
`NVF_NETBOT_SPOTS=<x>,<y>,<z>;...` (Mojave units): bot `i` stands at spot `i` mod their
count, those sharing a spot on rings 200 units apart round it (`spot_in`); the server's
`bots` passes the variable on. The sixteen spots are the map markers' places in
FalloutNV.esm [observed: read from the owner's copy, not kept]: Goodsprings, Primm, Novac,
Nipton, 188 Trading Post, Boulder City, Camp McCarran, Camp Golf, Crimson Caravan Company,
Mojave Outpost, Sloan, Quarry Junction, Red Rock Canyon, Nellis Air Force Base, Bitter
Springs, HELIOS One. Same build and machine as §26.78, 30 Hz; NVF-STATUS over the minutes
after every bot was in, the span profile from separate runs.

| | 30 bots, Goodsprings grid (§26.78) | 50 bots, 16 places | 150 bots, 16 places |
| --- | --- | --- | --- |
| joined | 30 | 50 | 150 (no panic, no kick) |
| work_ms mean / p95 / max | 13.3 / 15.1 / - | 49.0 / 63.5 / 70.6 | 245 / 556 / 744 |
| frames a second | 30 | 20.5 | 6 |
| physics cells / script cells / NPCs | 39 / 58 / 37 | 161 / 403 / 335 | 165 / 393 / 329 |
| memory (private) | 1.64 GB | 2.6 GB | 2.7 GB |
| sent by the server | | 12.0 MB/s (240 KB/s a player) | 20.8 MB/s (139 KB/s a player) |
| process cycles | 2.5 G/s | 5.4 G/s (main thread 3.0 G/s) | 4.7 G/s (main 2.8, network 0.77) |

50 bots in sixteen places miss the 33 ms budget; 150 do not keep up at all. The areas
are the same at 50 and 150 (about 160 physics cells), so what grows from 49 to 245 ms is
the cost of each player, not of the world.

**Where a frame goes** (span ms a frame, all threads, profiler build):

| span | 50 bots | 150 bots | what it is |
| --- | --- | --- | --- |
| `online::tables` | 12.8 | 136.5 | waits for the network thread's lock (below) |
| `cast_shape` + `move_shape` + grounded/friction | 19.6 | 52.7 | the stand-ins' character controller |
| `player::step` | 6.4 | 15.2 | the stand-ins' steps (holds the controller's spans) |
| `online::social_mates` | <0.7 | 16.5 | a list of every other player, rebuilt and compared each frame; takes the lock too |
| `phys::tick` / `npc_plan` / `query_refresh` / `refresh_detect` | 6.4 / 4.9 / 3.3 / 2.5 | 15.2 / 10.6 / 5.7 / 4.6 | physics; the broad phase holds 20,845 colliders at 150 |
| `script::run_scripts` | 6.7 | 9.9 | 400 script cells |
| `replication::replicate` | 1.2 | 9.6 | |
| transform propagation | 8.2 | 9.7 | |
| `control::place_camera` | 1.5 | 0.9 | a camera nobody looks through |

**The lock** [hypothesis, from the code and the spans]: the server's `net::Link` keeps its
`Session` in a `Mutex` that the `online-net` thread holds for a whole `Session::tick`,
which sends every round to every player (states, NPC pages, names: a loop over the
peers each). `online::tables` does almost nothing itself but is the frame's first call
on the link (`link.me()`), so it waits out the tick; with 150 players that is 137 ms a
frame. The fan-out is n² (each player hears every other), so it grows faster than the
players. The network thread itself used 0.77 G cycles a second, so most of the wait is
the lock being held, not work on the main thread.

**Also seen**: AI separation looked at 16.3 million pairs in 10 s with 50 bots (88,000 a
frame, every body against every body across all areas, `separation_pairs`); 120 of the
150 bots had their moves refused as "in the air" because a map marker's height is not
the ground (they stood where the server held them; the load on areas and the network
is the same). 

**What would help, most first** (not done):
1. The network lock: build the round's packets outside the lock, or hand the frame's
   updates to the network thread by a channel, so the main thread never waits on a tick.
2. Interest management: send a player only the players and NPCs near it (by area or
   distance), not every other: the traffic (240 KB/s a player at 50 is about 2 Mbit/s;
   50 players need about 100 Mbit/s up from a host) and the n² work fall together.
3. The stand-ins' character controller: 0.35 ms a player at 150; a cheaper move for a
   player the server only checks (its own game already moved it), or fewer casts.
4. `social_mates` and the like: only on a game with a screen; a server has no wheel.
5. AI separation by area, not across the whole server.

### 26.73 Hit effects online: poison, burning and critical effects reach players and NPCs (2026-12-10)

**What was wrong** [observed in the code]: no hit effect (docs/spec-notes/hit-effects.md)
ever applied online. (a) A player's hit on an NPC reaches the server as another game's hit
(`nvf_play::combat::remote_hits`), which applied it with no magic items and no critical
effect: a flamer or the Shishkebab never set anyone burning, the Holorifle's, Lanius's
and Meanie's area effects never spread, a weapon's critical effect (WEAP CRDT) never
came. (b) An NPC's hit on a player (a cazador's poison, a radscorpion's sting, a flamer's
burning) stops at the player's stand-in (`hit_actor`: "another player's: their game takes
it") before the effects are applied, and the hit sent to the player's game has no room for
them.

**Now**:
- (a) `remote_hits` gives another game's hit on an actor the effects this game's own hit
  would give (`remote_hit_effects`): the weapon's object effect, or the attacker's unarmed
  attack effect ([`hit_items`] with the shooter's stand-in as the attacker), and the
  weapon's critical effect on a critical; a blast (one with `blast_at`) its explosion's
  object effect (the weapon's projectile's EXPL `EITM`: an incendiary grenade's). A
  weapon's effect with an area spreads (`spread_hit_areas`), a blast's does not, as here.
  Log: `combat: <stand-in>'s hit (another game's) on <target> carries <items>`, then the
  usual `hit effect: …` and `critical effect …` lines. A player's hit on another player
  goes the same way and reaches (b).
- (b) `hit_actor` keeps a hit's effects on a stand-in beside the hit
  (`CombatStats::online_effects`, `StandInEffects`); the server (`online::stand_ins`) puts
  them on the stand-in as the game puts them on any actor (`apply_stand_in_effects`:
  `hit_effects::apply`, and a critical effect that is not On Death). Not on a player in
  godmode, nor by a hit friendly fire drops. An On Death critical effect is left to the
  server's death (`online::life`).
- The stand-in's health is the player's (stage 2), so what the effects take off it each
  second goes to the player's game: `HitEffects::health_drains` reads each hit effect's
  Health change on a stand-in (what it applied so far, by effect id) against the last
  look; the server sends it a whole point at a time as a hit with location
  `EFFECT_LOCATION` (-1001), `taken`, the effect's item as its weapon; the client takes it
  off its health as it is (no flash, no limb, no armour, no hurt told back: the hit
  excuses the fall, `holdings`). A dead stand-in's hit effects are dispelled, so its
  player comes back without them. No protocol bump: an older client would take such a
  hit as one at no body part.

**Open**: the poison on a player's weapon (`fnv_game::weapon_poison`) is that player's
game's state and still does not reach the server's NPCs. The player's own game shows no
effect icon or burning on itself (only the health). Less than a point left when an
effect ends is not sent (the health check of `characters` mends a larger parting).

**Live check for the batch**: a netbot or player hit by a cazador (or a Flamer NPC) on the
server: the server's log says `hit effect: Cazador Poison on <stand-in> by …` and the
player's health falls by the second after the hit (debug: `online: hit effect … took …`);
a player with a Flamer or Shishkebab on an NPC: `combat: …'s hit (another game's) on …
carries Burning` and the NPC's health falling. Godmode: no `hit effect` line on its
stand-in.

### 26.74 A player's defender perks count online: Toughness, Stonewall, Dream Crusher (2026-12-10)

**What was wrong** [observed in the code]: the server takes the armour step of every hit on
a player's stand-in (`nvf_play::combat::armoured_damage`, stage 2), and the target's perk
entries in it (`hit_perks`) were asked only of the game's own player and its teammates. A
stand-in holds no perks (`OnlineCharacter::put_on_actor` leaves the `Character`, perks
included, beside it), so none of a player's defender perks ever counted online: entry point
56, Modify Damage Threshold (defender) (Toughness, Sub-Dermal Armor, Stonewall, Hit the
Deck, Bonds of Steel, the trait Kamikaze), and 36, Modify Enemy Critical Hit Chance (Dream
Crusher) (docs/spec-notes/perk-entry-points.md §2).

**Now**: `Game::stand_in_perks` (not saved) holds each stand-in's character's perks and
traits, set by the server from the characters it keeps every frame they change
(`online::characters`, after the progressions; a level-up's or an admin's `perk` shows at
once), and dropped with the stand-in. `Game::held_perks` counts them as the stand-in's own, so
every perk entry asked of a stand-in is its player's, with the stand-in as the owner (its
actor values, its worn armour) and the attacker and weapon on the tabs as for anyone:
- a hit on a player from an NPC or another player: the armour step on the stand-in
  (`armoured_damage` → `hit_perks`, now holding for a stand-in) adds entry 56;
- an NPC's critical roll on a player: the NPC's blow and shot paths already ask the
  target's entry 36 through `hit_perks`, which now hold for a stand-in;
- a blast on a stand-in (`blast_entry_ops`): the target's entry 56 by the same rule.
The armour step's log line names the target's perks that applied: `combat: a hit on <stand-in>
from another game: … dealt, the target's perks: Toughness`.

The stand-in gets no perk abilities from this (`wants_perk_sync` looks at `RefExtra::perks`
and teammates only): the character's abilities are already among its effects. Cheap per
hit: one map lookup more than before; the frame compares the small perk maps.

**Open**: a blast's hit on a stand-in has DT and DR taken twice, once in the blast's own
step and again in the server's armour step (which has no `ArmourIn` for a blast); seen in the
code while doing this, not changed here. Companion Nerve and Ferocious Loyalty stay off on
the server (owner 2026-12-10: not needed online).

**Live check for the batch**: `perk <player> Toughness` on the server console, then an NPC
or a netbot hits that player: the server's line `combat: a hit on <stand-in> from another
game: … the target's perks: Toughness` and a lower `dealt` than before the perk.

### 26.75 The Lua `damage` hook holds for a player's hit on a player (2026-12-10)

**What was wrong** [observed in the code]: the `damage` hook (§26.63) was asked where a
player's hit is heard (`online::events`) and its answer was put in the hit's `dealt`; but a
hit on a player's stand-in then gets the server's armour step (`stand_ins`,
`armoured_damage`), which works the damage out again from the damage before armour
(`RelayedHit::armour`'s `raw`). So the hook's number was thrown away: a script that halved
PvP damage or doubled it changed nothing.

**Now**: the hook is asked in `stand_ins`, after the armour step and the `npc-damage`
multiplier, for a hit whose attacker and target are both players' stand-ins (the sessions
by their stand-ins). It gets the damage after the victim's armour (DT, DR, resistances, the
victim's perks: §26.74), and its number is what the victim takes; the limb damage is scaled
with it, as the armour step scales it. Log: `online: <attacker>'s hit on <victim>: <n>
after armour, <m> by a script` when the number changes. `can_damage` stays where it was
(refused hits are refused before anything else). The API note of §26.63 and
`tools/online/scripts/README.md` say which value the hook sees.

**Live check for the batch**: a package with `nvf.hook("damage", function(a, v, n) return n
/ 2 end)` and `pvp = 'on'`; one netbot or player hits another: the server's line `… after
armour, … by a script` with half, and the victim's health falls by that.

### 26.76 Real-time VATS without its critical meter: lock-on hits roll criticals as any hit (2026-12-10)

The owner, 2026-12-10: "в real time vats я бы вообще вырезал заряжание крита. Пусть просто
стреляет и крит прокает как и обычно". Done for real-time VATS everywhere (online, and solo
with the V.A.T.S. style Real time), behind no setting: nothing in single player needs the
meter.

- **Cut** (`nvf_play::rt_vats`, `fnv_combat::rt_vats`, `nvf_play::combat::LockLink`): the
  critical meter (`CritMeter`, `fCritChargePerHit` a hit), its key F (`iKeyCrit`; F is no
  longer held back from the game while locked), the armed critical of `fCritDamageMult` 3
  times the damage (`LockLink::crit_armed`, `crit_now`, its shotgun-pellet rule), and
  `bNoNaturalCrits` (`LockLink::no_crits`, which turned the player's rolled criticals off;
  §26.71 had kept it for solo only). The panel beside the aimed limb lost the critical
  meter and its line ("F) CRITICAL", "CRITICAL ARMED") and is shorter by them.
- **Now**: a lock-on hit rolls its critical as any hit does (`fnv_combat::damage::hit`:
  Luck, the weapon, perks, sneak attack criticals). The lock still hears of each hit
  (`LockEvent::Hit { critical }` is now the rolled critical): log `realtime vats: hit for
  <n>[: critical]`, and the summary's `criticals` counts rolled ones. Online the server
  already judges a hit's critical by its own roll (`online::server::hits`, §26.71); it had no
  special case for the armed critical, so nothing changed there.
- **Settings**: the four are retired (`fnv_combat::rt_vats::RETIRED`): an INI that has them
  logs `realtime vats: [RealtimeVats] <name> is retired and ignored`, and a section written
  with the defaults no longer has them. docs/spec-notes/realtime-vats.md §6-8 say so.

**Live check for the batch**: lock on (V) a hostile and shoot: no meter on the panel, F
toggles the view as outside the lock; now and then `realtime vats: hit for …: critical` in the
client's log and, online, `hits: player N's critical on … taken` on the server.

### 26.77 After a reload the server judges a shot by the ammunition it fits, not the strongest held (2026-12-10)

**What was wrong** [observed in the code]: the server judges a player's hit by its own
reckoning with the ammunition loaded (`online::server::hits::judge`, §26.21, §26.37). It
knows the kind loaded only as the kind spent last, and not after a reload since (`Hits::loaded`;
spends are told about a second late, `holdings::HOLD`). Then it reckoned every kind the player
holds and kept the one with the most damage before armour; `bound` cut the client's hit to
that reckoning, the ammunition's DT and DR changes included ("its ammunition's armour
changes": the client's were replaced whenever they were kinder than that kind's). So right
after a reload with armour-piercing rounds and hollow points in the inventory, an honest AP
shot was given the hollow point's DT x3.

The figures [observed: `fnvtool combat weapon --form WeapNVServiceRifle --ammo …` on the owner's
install with the DLCs, 2026-12-10], 5.56mm: plain no effect; hollow point (Ammo556mmHollowPoint)
Damage x1.75, DT x3; armour-piercing (Ammo556mmArmorPiercing) Damage x0.95, DT -15; surplus
Damage x1.15; .223 Damage x0.9; match hand load Damage x1.15. The hollow point has the most
damage before armour, so it was the one picked, and the AP's DT -15 is "kinder" than its x3, so
the DT x3 replaced it. (10mm has no AP kind: hollow point x1.75 / DT x3, JHP hand load x1.65 /
DT x2.)

**Now** [design]: when the kind loaded is not known, the hit is reckoned for each kind usable
(as before), and judged by the first kind it fits whole (`fit_kind`: `bound` would cut nothing,
so its damage before armour is within that kind's with the slack and its DT and DR changes are
no kinder than that kind's). Only a hit that fits no kind is cut, as before, to the most
generous kind (`most_generous`), whose damage and armour changes then go together. The damage
and the armour changes are never taken from two different kinds. The critical chance is the
most generous kind's (ammunition does not change it). Debug line: `hits: player N's hit on
… with …: the kind loaded is not known; judged as <ammo> of <n> kinds`. Unit test
`a_hit_is_judged_by_the_kind_of_ammunition_it_fits` with the 5.56mm figures.

**Then the loaded kind told** (owner 2026-12-10: "а почему просто не брать снаряжённый
патрон?"), protocol **189**: the player's state names the ammunition its weapon in hand loads
(`PlayerState::ammo`, AMMO FormID, 0 for none; the client's `Combat::player_ammo`, sent only
with the weapon it belongs to). The state goes out several times a second, so the server
knows the kind from the equip and the reload on, before the first shot. The server
(`judge`, `told_kind`) takes the named kind when the state's weapon is the hit's and the
kind is one of the weapon's that the stand-in holds or was paid for lately (as `usable`),
and judges the hit's damage and its DT/DR changes by that kind alone. A kind not held (a
forged armour-piercing round) is not taken (debug: `hits: player N's game names … loaded in
…, not one held: judged by the kind spent last`): the kind spent last, else the per-kind
fit above. An older game names none (0) and gets the fit. Netbots are not judged (`judge`
lets the server's own bots be), so they send none. Unit test
`the_kind_named_loaded_is_taken_if_held`.

**For the batch merge**: protocol 188 is the damage numbers' (`online/fct-players-0`,
§26.70), carried by `online/rtvats-crits-0`; this branch says 189 with only 187 under it. The
merge keeps 189 and both history lines. `golden-packets.txt` (nvf-net) is not rewritten here:
the state message has four bytes more, so the batch runs the nvf-net golden test with
`NVF_GOLDEN_WRITE=1` once after the merge, as for 188.

**Live check for the batch**: a player with 5.56mm AP and hollow point rounds in the
inventory, Service Rifle loaded with AP, shoots an NPC in armour right after a reload: no
`hits: … damage … (its ammunition's armour changes)` line on the server; then with hollow
points loaded, the same. A netbot (unjudged) is no check of this.

### 26.78 What the dedicated server spends its frames and memory on: a profile (2026-12-10)

A diagnosis, no code changed. The p1-server tip `3fb371aa0` built `--release --features
profile` (Bevy's spans, `profile.rs`), run headless at the default 30 frames a second in
Goodsprings with netbots (`bots <n> <s> <spacing>`), the machine otherwise idle (CPU load
1 %). Per frame numbers are means over the windows after every bot was in.

**A measuring trap** [observed]: the `cpu <c> ms a frame` of a `profile:` line (and any
`GetProcessTimes` reading, Task Manager's too) undercounts this process about 8 times: with
10 bots it said 55 ms of processor time a second while the threads' cycle counters
(`QueryThreadCycleTime`) said about 2 G cycles a second, about 450 ms. The span times and
`work_ms` are right; read processor time from cycle counters, not from that field.

**Frame work** (`work_ms` of NVF-STATUS, the budget at 30 Hz is 33.3 ms):

| load | work_ms mean (p95) | process CPU (cycles) | main thread |
| --- | --- | --- | --- |
| no player, world loaded, no profiler | 5.5 | | |
| no player, with the profiler | 9.2 | | |
| 10 bots 150 units apart (one area), profiler | 11.8 (13.8) | ~2.0 G cycles/s (~0.45 core) | ~1.0 G/s |
| 10 bots 2048 apart (each its own area), profiler | 17.7 (18.9) | ~2.0 G cycles/s | ~1.0 G/s |
| 30 bots 2048 apart, profiler | 18.9 (23.5) | ~3.0 G cycles/s (~0.7 core) | ~1.3 G/s |
| 30 bots 2048 apart, no profiler | 13.3 (15.1) | ~2.5 G cycles/s (~0.55 core) | ~1.0 G/s |

The profiler's own spans add about 3.7 ms a frame. What grows the cost is the number of
simulated areas (cells with physics and NPCs: 39 physics cells, 58 script cells, 37 NPCs
with 30 bots), not the number of players: 10 bots in one place cost less than 10 apart.
Two frames in 2,400 went over 40 ms with 30 bots; the rarer spikes (60-300 ms) come with a
cell loading (`phys::stream`, `nav::find_path`, `SpawnScene`, skinned-mesh bounds).

**Where a frame goes, 30 bots** (span ms a frame, every thread summed, profiler build):

| group | ms | biggest spans |
| --- | --- | --- |
| physics | ~5.9 | `phys::tick` 1.30, `phys::npc_plan` 1.05, `phys::query_refresh` 1.02, `phys::refresh_detect` 0.83, `cast_shape` 0.42, `move_shape` 0.38, grounded/friction 0.28, `hitvol::sync_volumes` 0.26, `phys::rapier_step` 0.21 |
| transforms | ~3.6 | `transform propagation worker` 3.01, `propagate_parent_transforms` 0.56 |
| online | ~2.5 | `online::stand_ins` 0.78, `replication::replicate` 0.68, `online::lobby` 0.51, `world::share_npcs` 0.33, `online::send` 0.17 |
| AI and scripts | ~3.0 | `script::run_scripts` 0.76, `social::target` 0.70, `locomotion::drive` 0.47, `residents::drive` 0.43, `ai::think` 0.23, `detection::measure` 0.21, `idles::drive` 0.15 |
| the player's step | 1.31 | `player::step` (the stand-ins' steps) |
| drawing and UI left on a headless server | ~1.5 | material specialization 0.31, `ui_layout_system` 0.26, `check_dir_light_mesh_visibility` 0.21, `mark_dirty_trees` 0.14, `Assets` 0.13, visibility culling 0.10, skinned bounds 0.08, UI stack 0.08, `tiles::write` 0.07 |

The idle frame (5.5 ms with nobody on and almost no system doing work) is the cost of
running the schedules themselves: the server keeps every plugin of the game, hundreds of
systems that each start and return [hypothesis: per-system dispatch; not measured apart].
The counters (`NVF_PLAY_TEST_PROFILE_COUNTS`) with 30 bots: 0.6 path searches a second,
all hits (a cache of failed searches would save nothing at this load; one already
remembers a failure 5 s), 13,000 separation pairs a second, about 1,270 actor hit-volume
colliders written each frame of 3,900 in the broad phase.

**Threads**: the main thread runs about 1.0-1.3 G cycles a second (a quarter of a core);
six pool threads about 130-180 M cycles a second each even with 10 bots in one place
[hypothesis: the task pool's spinning between parallel systems]; one other thread
about 480 M with 30 bots apart, 100 M with 10 together (not named: Rust's threads carry no
Windows thread description here).

**Memory** (private bytes, sampled every 0.25 s): about 700 MB before Bevy's app is built
(the plugins read, 297 MB of masters, the nav graph of 826,351 triangles); then about
+700 MB in the next 2 s while the data tables are built (script build: 628,464 winning
records, 80,627 script units; sfx 3,646 sounds in 642 ms; radio 1.2 s; music; physics'
square index); a peak of 1.8 GB while the first cells load, 1.49 GB idle after, 1.64 GB
with 30 bots (about 5 MB a bot's area). The client-only parts the server still builds at
start [observed in its log]: the player's body rigs and Pip-Boy, radio, music, sfx
tables, the sky dome and weather, the settings menu written for the launcher.

**Candidates, by expected gain** (not done):
1. Headless schedules: leave out the plugins and systems of drawing, UI, sound and the
   player's body on a server (the idle 5.5 ms and the ~1.5 ms of drawing systems; the
   tiles menu build and skinned bounds in spikes).
2. Transform propagation (3.6 ms): only actors, hit volumes and what physics reads need
   world transforms on a server; static meshes of loaded cells do not.
3. Physics broad phase: the hit-volume rewrite each frame (`query_refresh`,
   `refresh_detect`, 1.9 ms together).
4. Threads: the pool's idle spinning, and whole areas simulated apart could run in
   parallel (the owner's "threads" idea); path-failure caching shows no gain now.
5. Memory: the start's data tables (one 700 MB step) and client-only data at start.

### 26.79 A body looted stays dressed (2026-12-10)

Branch `online/corpse-undress-0` (from `online/p1-server` 3fb371aa0). No protocol, database
or save change.

**The owner's report** (2026-12-10): a dead NPC's body loses what it wears as it is looted;
before, when its menu opened, now as soon as the crosshair is on it (Quick Loot opens it,
§26.65).

**Why** [observed in the code]: a client puts the server's view of an open container
(`Stash::View`, form and count only) in its world. For a pocket and a merchant it kept what
the owner wears, for a container or a body it made the inventory anew of plain stacks: the
body's worn items, put on it by the server's look (`World::wear_as`), lost their worn mark
and the corpse was drawn without them. Quick Loot on a server watches its body as an open
menu, so the view, and the undressing, came with the crosshair. (The glances' mirror,
§26.65, already kept the extra data.)

**Fix** [design] (`stash::held_as`): a container's or a body's view, as the glances' mirror,
keeps this game's stacks with their extra data (worn first, then a condition or mods) as far
as the server's counts go, and adds the rest plain; what the server no longer holds goes
(a taken armour leaves the body). Test `a_bodys_view_keeps_what_it_wears`.

**Checked**: clippy (`nvforever`, `--all-targets -D warnings`) only; the build and live
check are the next batch's. What it should see: aiming at and looting a dead NPC (Quick
Loot on and off, the menu) leaves its body dressed; taking its armour takes it off the body.

### 26.80 The network lock and the radio's lines: 150 players from 6 to 20 frames a second (2026-12-10)

From §26.72's diagnosis (the owner: "да давай"). **Measured first**: `NVF_NET_LOCK_STATS=1`
(a measuring aid, kept) prints every 10 s from the network thread how long the game's
calls on `net::Link` waited for the session's lock and held it, the network thread's ticks
and their longest, and the eight `Link` methods that cost most (by line). With 150 bots in
the sixteen places [observed]: the game's calls held the lock 4.0-4.7 s of every 10 and
waited 1.3-1.6 s; one method held almost all of it, `send_table_action` (about 100 calls a
second, 4.3 ms each); the network thread's ticks held it 2.5 s more, the longest 90-200 ms.

**Two causes, two fixes**:
- **Sends under the lock**: each packet was sealed and sent (a system call) while the
  session was locked, by whichever thread made it; a table action goes to every player
  `HIT_COPIES` (3) times, 450 sends at 150 players. Now a `Link` on a plain UDP socket
  keeps the sealed packets in an outbox (`Transport::defer_sends`, `take_outbox`); the
  network thread takes them with the tick's own and sends them all after it lets the lock
  go, on a second handle of the socket (`udp_clone`). Sealing (the per-link counters)
  stays under the lock. A noisy or simulated wire (netbot's noise, the tests) sends at
  once as before; dropping or restarting the link sends what is left before the goodbye.
- **The radio's lines every frame**: the server, as the host, tells its players the line
  each radio station is saying (`online::audio`, `LINE_EVERY` 5 s, or when it changes).
  The line's start is worked out each frame from two clocks, so it differed by a little
  every frame and every playing station's line went out again every frame, to everyone,
  three times. A start within `STARTED_SAME` (0.05 s) of the one sent is the same line now.

**After** (same build and spots as §26.72, NVF-STATUS without the span profile):

| | before: work_ms mean / p95 / max, fps | after |
| --- | --- | --- |
| 50 bots | 49.0 / 63.5 / 70.6, 20.5 | 37.5 / 42.4 / 46.9, 26.0 |
| 150 bots | 245 / 556 / 744, 6.0 | 56.9 / 118.9 / 169.7, 20.0 |

With 150 bots the game's calls waited 0.02-0.04 s of 10 (the longest 2 ms), the network
thread ticked 570-720 times in 10 s (its lock held 0.2 s); private memory 2.1 GB against
2.7 before. All 150 joined, no panic. What leads a frame now (span profile, 150 bots):
the stand-ins' character controller (`cast_shape` 8.3, `move_shape` 8.0, grounded 5.1,
`player::step` 6.7 ms), transform propagation 8.0, scripts 7.6, physics' NPC plans 5.1.

**Left**: 50 bots in sixteen places still miss 30 frames a second (37 ms); the next
steps are §26.72's: interest management (the server sent 37 MB/s to 150 bots), the
stand-ins' controller, transform propagation. Still about 140-280 table actions a second
go out with 150 players (other shared state: perks, talk, the Pip-Boy station), each
to everyone.

### 26.81 The agent bridge: an AI agent plays a character the player's own way (2026-12-10)

The owner's ask (2026-12-10): a bridge for automatic play. The client gives structured
observations (who is near, the inventory, the conversation) and takes meaning-level
commands that go the player's own way and that the server checks; separate `qa` commands
behind a flag; an MCP adapter on top. The design and its estimate were a Claude Doc of the
same day ("MCP для управления игроком и NPC"); this is its first two steps, the bridge in the
real client and the adapter. NPC intents and an AI director are not started.

**The bridge** (`engine/nvforever/src/agent_bridge.rs`) [design]: `--agent-bridge <port>`
(`NVF_AGENT_BRIDGE`) listens on 127.0.0.1 only, one JSON object a line each way
(`{"id","cmd","args"}` → `{"id","ok","result"|"error"}`); a connection starts with
`hello` (the `--agent-bridge-token` when one is set; schema 1). Requests are served in the
play's Input set after the keys were read, at most 16 a frame. The commands:
- `observe`: the play state; the player (place, cell, heading, health, sneaking, weapon out);
  the activatable references near (this interior, or the 3 × 3 exterior cells round the
  player and the world's persistent cell, and references made in play), each with its name,
  the action E would do (`activate::describe`), distance and, for actors, health; the
  crosshair's target; the open menu's rows (both sides); the conversation (who, the line
  said, the choices with their index and topic); the corner messages (a count and the last
  32, `CornerMessages::recent`); the online chat heard; the other players
  (`OnlineState::agent_view`); the walk's state.
- the player's own ways: `look`/`look_at`, `move` (the movement keys for some seconds),
  `walk_to` (over the navmesh of this space, `fnv_nav::Follower`, else a straight line; a
  door on the way ends the walk with its FormID for the agent to activate, so a door is gone
  through as a player goes through it), `activate` (sets `ActivateNext`, as E; refused
  beyond 250 units from the eye: walk to it first), `dialogue` (a `dialogue::Step` given to
  the screen, `DialogueScreen::agent`, answered when the screen took it; the conversation is
  not left by the unattended rule, `set_piloted`), `menu` (`MenuInput` commands: take,
  store, equip, drop, take all, store all, accept, close), `open_inventory`, `use_item`
  (`hotkeys::use_slot`, as a hotkey), `control` (sneak, weapon, aim, fire, reload, view),
  `key` (a key held down, PreUpdate), `say` (the online chat), `screenshot` (a PNG in the
  temp folder, answered when written), `wait`.
- `qa` (`--agent-bridge-qa`): on an online server they are sent as the admin's chat commands
  (`/give`, `/god`, `/xp`, `/level`, `/perk`, any `/` line), which the server allows only
  to its admins (§26.66); offline `give` and `goto` act here. No online teleport.

Everything a player can do goes through the same paths the keys take, so on an online server
the server checks the bridge's steps as a player's: activation, menu moves, trades and chat
are the client's ordinary messages. With the bridge on, the navmesh is loaded (as for NPC
trips). In `nvf-play`: `DialogueScreen::agent`/`agent_done`, `dialogue::offers` public,
`CornerMessages::recent`, `ChatBox::heard`.

**The adapter** (`engine/nvf-net/src/bin/nvf-mcp`) [design]: an MCP server on stdio
(JSON-RPC 2.0, one message a line: `initialize`, `tools/list`, `tools/call`, `ping`),
written on serde_json alone. `nvf-mcp --client <name>=<host:port> [--client ...] [--token
<t>]`; each bridge command is a tool (and `raw` for any), with `client` asked for only when
there are several games; `screenshot` comes back as an image. A broken link is not retried
with the same command (it may have been done); the next call connects again. For Claude Code:
`claude mcp add nvf -- nvf-mcp --client me=127.0.0.1:7781`, the game started with
`--agent-bridge 7781`.

**Checked**: clippy only (`nvforever`, `nvf-play`, `nvf-net`, `--all-targets -D
warnings`), the batch rule (2026-12-09). **Left for the batch**: a build; a live check with a
real client on a server and `nvf-mcp` driving it (observe, walk to Chet, talk, barter a
Stimpak, take from a container, say); that `menu` take with a count (One, then the prompt's
Amount and Ok in one frame) takes the count asked; the reach of 250 units against large
references (doors, counters) measured to their middle.

### 26.82 Batch 2: nine branches, one build, one live check driven over the agent bridge (2026-12-10)

`online/batch-2` (from `online/p1-server` 3fb371aa0) merges `online/rtvats-crits-0` (with
`online/fct-players-0` under it), `hit-effects-0`, `defender-perks-0`, `lua-damage-pvp-0`,
`ammo-loaded-0`, `corpse-undress-0`, `netlock-0` (with `profile-0`) and `agent-bridge-0`.
The notes are numbered apart (26.70 to 26.81, the code's notes with them); the protocol is
189 with both history lines, the golden packets rewritten once (`NVF_GOLDEN_WRITE=1`).
Conflicts in code: `stand_ins` takes both new parameters; `hits::judge` keeps the logged
critical and the per-kind reckoning. `crates/fnv-game/src/game.rs` is LF again (as on main).

**Checked**: clippy (`nvf-net`, `nvf-play`, `nvforever`, `--all-targets -D warnings`), a
`--release` build, then one live check [observed]: a server (ten masters, PvP on, the example
Lua packages without the arena, a halving `damage` hook), two windowed clients each with
`--agent-bridge`, and `nvf-mcp` over stdio driving both (a small JSON-RPC client in place of
an agent), netbots beside them.
- **The bridge and the adapter (26.81)**: both characters were made through it (the creator
  and the three script menus by `key`), walked (`walk_to`, `move`), aimed (`look`,
  `look_at`), fought (`control`, `use_item`), looted (`activate`, `menu` take and close),
  respawned, and were watched by `observe` and `screenshot`. Seen wanting: `observe` shows no
  menu while the character creator's menus are open, and `dead: false` with health for a
  placed NPC another game killed; `activate` calls a body's action "Talk"; `control
  {third_person: false}` did not leave the third person view until a respawn; a walk does
  not get out of a pile of bodies; recoil stays in the pitch, so every shot needs its aim.
- **Damage numbers (26.70)**: the shooter's game logged `combat text: 13 on … (the server's
  FF000005)` and showed the number over the other player; the other's showed the red `-20`.
- **Rolled criticals (26.71, 26.76)**: 4 of 27 pistol hits on a player at an 18 % chance
  (Luck 10, Built to Destroy), `hits: player 5's critical on … taken (18.0 % chance)`; the
  laser rifle at 24.5 %. The lock-on panel (V on a young cazador) shows the limb and the
  chance, no meter.
- **Hit effects (26.73)**: a Flamer on bighorners: `… carries EnchFlamerEffect` and
  `hit effect: EnchFlamerEffect … -2.0 Health/s`; a cazador on each player's stand-in: `hit
  effect: CazadorPoison on 0xFF000003 …`, none while the player was in godmode; three laser
  kills by a critical: `critical effect LaserDisintegrationFXSpell … (on death)` and `ash
  pile … replaces the body`, the piles drawn in the other client. The poison's drain by the
  second was not seen (both players died within two seconds of it).
- **Defender perks (26.74)**: `perk Tester2 Toughness`, then a player's pistol hit: `13.2
  before armour, DT 3.0, 10.2 dealt, the target's perks: Toughness` (13.2 dealt before). A
  netbot's hit carries no armour side, so it is no check of this.
- **The Lua hook in PvP (26.75)**: `Bot1's hit on Tester1: 8.0 after armour, 4.0 by a
  script`, and the victim's game took 4.
- **The ammunition loaded (26.77)**: Service Rifle on a Fiend, armour piercing loaded: `14.1
  before armour, DT 0.0, 14.1 dealt`; swapped to hollow points and reloaded: `26.0 before
  armour, DT 14.1, 11.9 dealt`; no hit cut for its ammunition's armour changes. Seen beside it
  and not changed: every hit is logged as `beyond what its game told it spent`, and the kind
  the server then spends off the stand-in is the kind held most, so with two kinds held it
  goes AP, HP, AP, HP whatever is loaded (`Hits::pay`); it should spend the kind loaded.
- **A body stays dressed (26.79)**: aiming at a body (the glance) kept it dressed, but
  opening its menu undressed it in the looter's game, a placed body and a spawned one alike:
  `nvf_play::menu` emptied this game's copy of the contents until the server's came, and
  `held_as` then had nothing worn to keep. **Fixed on the batch** (d5006be9e): the worn
  stacks stay meanwhile. On the rebuilt client the menu's opening changes no outfit, the row
  reads as worn, and taking the outfit takes it off the body.
- **The network lock (26.80)**: with both clients on, 30.0 frames a second idle and with 52
  players (50 netbots 300 units apart, 16.8 ms of work a frame), 25.9 with 150 players
  (28.1 ms), 1.6 GB; the clients held 60. The bots stood in one place, not in §26.72's
  sixteen, so the figures are not that table's.
- **The radio (26.80)**: both clients tuned to Mojave Music Radio (`NVF_PLAY_TEST_RADIO`)
  and each was told of the other's Pip-Boy; which line plays is logged at debug level only,
  so that both hear the same is left for ears.

Also seen [observed]: an account whose game dropped without a goodbye is "playing already"
for about a minute; hits on a body are still judged and logged as criticals; the reply of
`spawn` with a count names one reference twice; a netbot's character made in 25 seconds was
not kept (the client that logged in after it made its own).

The test build is this branch's tip, `--release`; `nvf-mcp.exe` is in the test folder now.

### 26.83 The bank from a plugin, and B3: each bank's vault (2026-12-10)

Branch `online/bank-2` from `online/p1-server` 3fb371aa0 (B2 is there). The number is
after batch 2's (§26.70-82, on its own branch). No protocol change; no schema step (a
vault's rows are `items` of a new `owner_kind`).

**Terminals from a plugin** [design: the owner's "terminals in an ESP"]. Every placed
reference whose base is a terminal (TERM) with an Editor ID starting with
`NVFBankTerminal` (`bank::ESP_TERMINAL`), of any plugin the server loads, is a bank
terminal, found by Editor ID (never by FormID: a load order moves FormIDs), with the
ones `bank place` put down and those `[bank] terminals` names. `bank terminals` says each
one's source (`esp`, `placed`, `config`). The players' games are told the list as before
(§26.59); the plugin itself goes to them as the server's plugins do (§26.14).

**The plugin's bases** (`bank plugin`, `fnv_esm::edit::write_bases`): the server writes
`NVFOnlineBank.esp` into its home's `mods` folder (never the game's, never over a file
there), its one master FalloutNV.esm, made on the owner's machine from his own
FalloutNV.esm (no game data in the repository):
- `NVFBankTerminal` (TERM): a copy of `DefaultDeskTerminalUnlocked` [observed: 0x000E810B]
  with our own name "Bank Terminal", without its script (SCRI), password note (PNAM) and
  menu items (every subrecord from the first ITXT on: ITXT "starts a menu item" and the
  items follow the record's other subrecords [documented: schemas/fnv/objects.json TERM,
  xEdit wbDefinitionsFNV.pas]). Its welcome text and model are the copied record's.
- `NVFBankVault` (CONT): a copy of `LootSafeEmpty` [observed: 0x0011BC83] named "Bank
  Vault", without script, contents (CNTO) or their extra data (COED) [documented:
  schemas/fnv/common.json].
- Copied subrecords keep their FormIDs: the source is the plugin's first master, index 00
  in both [documented: esm.md, master indices]. New records are index 01, object IDs from
  0x800 [hypothesis, as `edit.rs`].

**Vaults (B3)** [design: the owner's decisions: free, 20 stacks and weight 200 a vault
from server.toml, each bank its own vault, the caps balance one account].
- A container is a bank's vault when its reference's Editor ID starts with
  `NVFBankVault`, else its base's (`NVFBankVaultPrimm`), or `bank vault-place` put it down;
  the bank is that Editor ID. A player who opens it sees its own vault at that bank
  (`Holder::Vault(public id, bank)`, kept as `items` rows of owner kind `vault`, owner
  `<public id>:<bank>`, read at start with the accounts). Two players at one vault see
  their own; another bank's vault is another. Vaults are not glanced at (§26.65): what
  their containers hold in the world is nothing.
- A take or a put is the stash's operation (§26.44, §26.46) between the player and its
  vault: one transaction, its command's number, the answer and the view after the commit
  (§26.55); condition and mods kept (§26.41). Reach is to the vault's reference.
- Refused, with a notice in the player's language: caps (money goes through the
  terminal), a quest item, a stack more than `vault-stacks` (20), more weight than
  `vault-weight` (200). No theft, no respawn clock.
- `[bank] vault-stacks`, `vault-weight`, `vault-base` (the container `bank vault-place`
  puts down: the plugin's `NVFBankVault` when loaded, else `LootSafeEmpty`).
- Console: `bank <player>` lists its vaults; `bank vault <player> <bank>` their items;
  `bank vault-place <player> [bank]` (kept, meta `bank-vaults`; every player is told
  its number), `bank vault-remove <number>` (what players keep there stays), `bank vaults`.
- Not yet: a banker's dialogue opening a hidden vault (an INFO result script's
  `Activate` on a vault far away) would be refused by reach; a later step may check
  reach to the banker instead.

**Netbot and smoke**: `hearvar <name> <text>` reads a number from the newest line heard
(the vault's notice); `online-bank` puts a vault down, Tester1 puts 3 Stimpaks in (caps
refused), Tester2 opens the same vault and sees its own, empty one, the console lists
both. Tests: `a_vault_is_each_characters_own_at_each_bank_and_kept_once` (two banks, two
characters, a copy heard again, read back, a write under way keeps the sum),
`a_vault_refuses_caps_quest_items_and_too_much`, `fnv_esm` `a_new_base_is_a_copy_under_its_own_id`.

### 26.84 Parties: made on the wheel, a kill's XP split, the ping and the map for the party alone (2026-12-10)

The owner, 2026-12-10: server-owned parties (invite, accept, leave, kick, a leader), made on
the interaction wheel; XP split between a party's members and no sharing outside a party; the
ping (C) only inside a party and for its members alone; "let the party's members be seen on
the map"; and made so that quests can ask who is in a party later. This is §23's first part
(branch `online/party-0`, protocol 190). [design] throughout; clippy only, no build and no
live check yet (the batch's).

- **The server's book** (`nvforever::online::party`, `Book`, pure and tested): a party is a
  leader and its members, at most `[party] max-members` (6). A player in no party invites
  another, and the first invitation taken makes the party with the inviter its leader; in a
  party only the leader invites and sends a member out; anyone leaves. A leader leaving
  hands the party to the member longest in it; a party left with one member is no more. An
  invitation waits 30 real seconds; a player holds one invitation at a time. A player whose
  session ends leaves its party: **parties are not kept by the database** (§23 wants them
  kept across log-ins; that is left).
- **Asked two ways.** The interaction wheel (§26.6's Trade and Caravan wheel,
  `nvf_play::online::social`) has a third slice, Party, at the top: on a player outside the
  party it reads "Invite to Party", on a member "Remove from Party" (the leader's) or "Leave
  Party". The wheel still opens on Trade. The invited player sees the social screens' Y/N
  prompt ("<name> invites you to a party"). The slice's picture is
  `Interface\Icons\NVForever\social_party.dds`, the owner's to add (no picture of the game
  is named for it; without the file the slice shows its words only). The chat's `/party`
  does the same by name: `/party` (who is in it), `invite <name>`, `accept`, `decline`,
  `leave`, `kick <name>`; a name is a character's whole name or the one that starts so. The
  answers are notices in the player's language (`[party]` of `tools/online/lang/*.toml`).
- **Over the link** (`nvf_net::repl::Party`, kind 16, the operations lane): a player's
  `Invite`, `Answer`, `Leave`, `Kick`, `Ping`; the server's `State` (leader and members
  with names, on every change), `Invited` (the invitation held, or none), `Places` (the
  other members, once a second) and `Ping` (a member's, named by the server). The server
  only hears a player in the world (`Phase::Playing`).
- **XP.** Before this a kill gave its killer all of its XP and every other player in the
  fight half of it (`fnv_game::online::kills`, `ONLINE_KILL_XP_SHARE`). That share is
  gone: **a player in no party shares with nobody**. In a party the kill's XP is split in
  equal parts (rounded down, at least 1) between the killer and the members within
  `[party] xp-range` (5000 units) of the kill in its space; `xp-bonus` percent is added for
  each member beyond the first before the split (0 by default: a party earns no more than
  one player, only together). A member far away or elsewhere earns nothing of it and takes
  no part. The server puts the membership on its game by stand-in actor
  (`Game::set_online_parties`), so the rule is the game's own. No other XP (quests, skill
  uses, discoveries) was shared before, and none is now.
- **The ping** (`nvf_play::world_marks`): on a server C pings only in a party ("Pings are
  for your party. Invite a player first." otherwise), goes to the server as `Party::Ping`
  and from there to the party's other members alone. A game on a server shows only the
  pings the server sends it. Left: the old table action (`tables::game::PING`) is still
  passed on by the network layer, so a changed client could send one, which honest clients
  now drop on a server; and the server does not read a ping's bytes beyond their length (64).
- **The maps.** On a server no player was on another's map (2026-12-01). Now the party's
  members are, on the Pip-Boy's world and local maps and the glance's
  (`pipboy::glance::OnlineMates`): a member near is drawn from its own state, a member too
  far for its state to reach this game from `Party::Places`. A member's mark is not a way
  to travel to it on a server. Players outside the party stay off the map.
- **For quests and scripts.** `fnv_game::online::party`: `Game::party_of(actor)`,
  `party_members`, `in_same_party`, `party_leader`. Lua: `p.party` (the party's number, nil
  in none), `p.party_leader`, `p:party_members()`, and the events `party_join(p, party)` and
  `party_leave(p, party)` (a party's last member hears `party_leave` when it ends). §23's
  group quests (one copy of a quest for a party), its script functions, the party's health
  on the HUD and a party chat are not built.
- **Settings**: `[party]` in server.toml, `max-members` (2 to 16), `xp-range`, `xp-bonus`.
- **Netbots** take no part: they ignore the new messages and send none.

For the batch's live check: the Party slice on another player and the Y/N prompt; `/party`
with its refusals; two members near a kill each get half its XP, a third player beside them
none, a member in another cell none while the killer gets all; C outside a party is
refused, inside it the other member sees and hears the ping and a third player does not; a
member in another cell is on the world map and gone from it after `/party leave`; a member
closing its game leaves the party (the last one is told it is no more).

Left for the batch too: `golden-packets.txt` is still protocol 189's (no test was run here);
it is rewritten with `NVF_GOLDEN_WRITE=1` on nvf-net's golden test, as for 189.

### 26.85 The server rolls the players' criticals (2026-12-10)

Owner 2026-12-10 ("а норм ли вообще что крит бросает клиент?" — then "да" to the server
rolling them). Before, a player's game rolled its own criticals and the server only kept
their count within what the chance gives (`Hits::critical`, `crit_within`, three
deviations and two over): a forged client could keep the rate honest and put its
criticals on the shots that matter. Branch `online/server-crits-0` from `online/batch-2`
(d431283ff). No protocol change.

- **The roll** (`hits::judge`, `Hits::roll`, `crit_rolled`) [design]: for each player's
  hit the server accepts (not a blast, which `judge` leaves to `authority`, not a netbot's,
  which it lets be), its own dice (`loot::Rng`, xorshift seeded from the clock) against the
  chance the rules give the character: `damage::crit_chance` in `rules_hit` (Luck and
  its critical chance effects, the weapon's critical multiplier, an automatic weapon's
  divided by its fire rate, the attacker's perks, the target's entry 36 through the
  stand-in perks of §26.74, now passed to `rules_hit` as `hit_perks` does). A sneak attack the server takes (its §26.37 checks) is
  always a critical, a weapon of critical multiplier 0 or a miss never.
- **VATS' bonus is no longer counted.** `rules_hit` had `in_vats: true` as a generosity
  for the client's claim; the server cannot tell a VATS shot (neither the hit nor the
  player's state says so; real-time VATS never counted as VATS in the player's own game
  either, only VATS mode's marked shots, `By::vats`), so now none [design].
- **Shotguns**: the player's game rolls each projectile's hit on its own (`c.rng` once a
  hit in the projectile loop, the critical bonus whole for each pellet,
  docs/spec-notes/damage-armour.md §3) and relays each pellet's hit as its own; the server
  rolls each of them on its own, the same.
- **The damage** (`recrit`): the client's `armour.raw` is its non-critical figure, or its
  critical one if its game claimed one (an older game). The rules' bonus before armour is
  `crit.raw − plain.raw` (the bonus scaled by the ammunition's Damage Mod, as `damage::hit`
  adds it), before the ammunition `crit.floor_base − plain.floor_base`. The claimed bonus is
  taken out, the rest cut to the rules' non-critical damage (`bound`, its slack), and the
  server's bonus added when it rolled one. Example, Service Rifle with hollow point, plain
  30 × 1.75 = 52.5, critical +20 × 1.75 = +35: a client sends 52.5 and no critical, the
  server rolls one → 87.5; a client sends 87.5 claiming one, the server rolls none → 52.5;
  a forged 200 → 52.5 × 1.25 + 3 = 68.6, +35 if the server rolled one. A hit with no armour
  step (`dealt` before armour) takes the bonus times the part's multiplier. The limb damage
  follows (`server_limb` from the reckoning of the server's roll).
- `h.critical` is the server's: the critical effects (§26.73, CRDT, the ash piles) and
  `HitCredit.critical` (the "Крит N" number, §26.70) follow it. PvP takes the same path
  (the target a stand-in). An NPC's on a player were the server's already.
- **The client** (`nvf_play::combat`): an online player's own blows and shots roll no
  critical (`Attacker::no_crits` while `CombatStats::relay` is set), the sneak attack's
  multiplier kept, so it claims none. Its game shows nothing of its own roll for those
  hits: they are relayed before the corner note, the critical effect and the kill count
  (`hit_actor`); the real-time VATS lock's `LockEvent::Hit` says no critical (a log line
  only since §26.76). What it shows of a critical is the server's `HitCredit`.
- Gone: `Hits::critical`, `crit_within`, `CRIT_SIGMAS`/`CRIT_FREE`/`CRIT_FADE`, the
  "critical refused" refusal and the info line of each critical taken (§26.70; now a
  debug line, `hits: player N's critical on … the server's roll (… % chance…)`). Unit
  tests `criticals_are_the_servers_roll` (0 never, 100 always, sneak always, multiplier 0
  never, 20 % of 10 000 rolls) and `the_hit_takes_the_servers_critical_either_way`.
- **Live check for the batch**: a character of Luck 10 with Finesse and one of Luck 1,
  200 hits each on an NPC with the same weapon (a real client; netbots are not judged):
  the debug lines' count near their chances (Luck 10 + Finesse ≈ 15 % × the weapon's
  multiplier, Luck 1 ≈ 1 %); a weapon of critical multiplier 0 never; a sneak attack
  always; "Крит N" shows on the server's criticals only.

### 26.86 A second death falls where it happens; no name tag left behind by a fast travel (2026-12-10)

On online/death-travel-0 (from online/batch-2 d431283ff). Two bugs of the owner's playtest
of 2026-12-10.

- **A player that died, came back and died again was seen for a moment where it died
  first** [observed by the owner]. Cause [read in the code]: a corpse's resting pose is kept
  by reference (`ragdoll::Ragdolls::rest`), so that a body drawn again lies where it lay; a
  player's puppet has one reference for all its lives (`PUPPET_REF` + its number). When the
  respawned player was drawn anew (§26.68), its body was taken away with its ragdoll still in
  the world, and `ragdoll::pose` kept where it lay; nothing forgot it. The next death's
  ragdoll (`ragdoll::start`) then began from that kept pose: the first death's place. Now a
  puppet's ragdolls and kept poses are forgotten (`Peer::forget_bodies`: every reference it
  has, the physics ragdoll, `rest` and `falling`) when its player goes down, before the
  death's hit is written, and when it comes back up drawn anew; log `online: <name>'s body
  <ref>: where it lay before is forgotten`. One lying knocked down here when it dies
  (`knockdown_falls`) keeps its ragdoll and dies as it lies. The player's own body was never
  in this (`death_cam` forgets its own).
- **After a fast travel a player's name tag stayed in the air where it had stood**
  [observed by the owner]. Cause [read in the code]: a player gone out of hearing (P4: a
  fast travel farther than `HEARING`, another worldspace, a door) sends this game no more
  states; `draw` takes its body away after `OUT_OF_HEARING` (2 s), but `social_mates` went
  on calling it "here" at its newest state, so the name tag and health bar
  (`nvf_play::world_marks`), with no head to follow, were drawn over its last feet. Now
  "here" also needs it heard (`Peer::heard`, the rule `draw` has: newest state younger than
  `OUT_OF_HEARING`, or lost); the tag goes with the body, and the wheel, the radio and the
  quips, which ask "here" too, leave it out as well. The same held for the seconds a
  player spends behind any loading screen.
- **Checked** [observed, 2026-12-10]: clippy only (`nvforever`, `--release --all-targets -D
  warnings`), by the batch rule. **Left for the batch's live check**: two players in
  sight; one dies, respawns far off, walks back and dies again: its body falls where it
  stands (the `forgotten` line at the second death, no body at the first place); one fast
  travels away: its tag is gone with its body within two seconds, and is back over its head
  when it returns.

### 26.87 Batch 2's findings fixed (2026-12-10)

The owner asked for the four findings of §26.82 to be fixed. On `online/batch-2`:

- **The loaded kind pays a hit.** `Hits::pay` took the kind paid most, else the kind the
  player held most of, so a player with two kinds was charged the fuller stack, whatever
  was in the weapon. It now takes the kind loaded first: the kind its game's state names
  (§26.77), else the kind spent last and not reloaded since (`Hits::loaded`); the old rule
  only when that kind can no longer pay. The line "beyond what its game told it spent" was
  the usual order, not a fault (a hit comes before its game's word of the shot, which then
  counts against the round the server spent, `Kept::advanced`): it is a debug line now and
  says so. Live [observed]: Service Rifle with 129 armour-piercing and 130 hollow point
  rounds, armour-piercing loaded, six hits: six of the armour-piercing spent, 123 and 130
  left.
- **The agent bridge.** `control`'s `fire_seconds` holds the view against the weapon's
  kick, on the reference `at` (followed as it moves) or where it looks; `look_at` takes
  `hold_seconds`. `third_person: false` ends the free camera round a holstered player too
  (that camera is a view from outside whatever the point of view says). A reference is
  dead by the game's word (`Game::is_dead`), not only by health this game reckoned, and a
  body's action reads Search. `observe` has `script_menu` (the code of a script's menu,
  which of character creation's it is, and what is chosen in those `nvf_play::chargen`
  draws) and each other player's `ref`. Live [observed]: six hits of six after one
  `look_at`, the pitch unchanged; both views in screenshots; a settler another game had
  killed read `dead: true`, Search; `script_menu` named the race menu of a new account.
- **A returning player's log-in.** The link keeps a quiet session for two minutes
  (`GRACE`) so that its game may come back by its token; a game started again with the same
  home does, at once [observed]. One that lost its token (another folder, another PC's
  copy) was a new session, refused "that account is playing already" until the grace
  ended. Now a log-in from the same address as the session that holds the account, while
  that session's link is quiet, ends that session and waits the frame or two its end takes
  (`accounts_server`). From another address the grace stands: anyone may ask for any name,
  and the password is checked only after the account is held. Live [observed]: the client
  stopped, started from a fresh home 5 s later: the old session "sent away: its account
  logged in again from its address while its link was quiet", the new one logged in and
  got the kept character.
- **Poison ticks.** Checked with a Bark Scorpion on a player without godmode [observed]:
  `hit effect: BarkScorpionPoison … Poison -3.8 Health/s for 30 s`, then on the server
  `hit effect BarkScorpionPoison took 1.1 health off player 4` three or four times a
  second and in the player's game `BarkScorpionPoison took 1.09 health (the server's hit
  effect)` for each. Nothing to fix.

The online game's own attributes window (`nvf_play::special_window`, no script's menu) is
in `script_menu` too: its values, the points left and the row chosen.

### 26.88 Batch 3: parties, the server's criticals, the second death; what its live check found (2026-12-10)

`online/batch-3` is batch 2 with its findings fixed (§26.87) and three branches merged:
`online/party-0` (§26.84, protocol 190, the golden packets written again),
`online/server-crits-0` (§26.85) and `online/death-travel-0` (§26.86);
`online/corpse-undress-0` was in batch 2 already. `online/p1-server`'s two bank commits
(§26.83, the vaults) are merged in too, so the test build loses nothing it had. One release
build, one live check with a server and two or three real clients driven over the agent
bridge.

Checked live [observed]:

- **Parties.** `/party` with none; an invitation shows its question (Y accepts, N declines,
  no answer in 30 s is a refusal); the list and the leader; a member's invite and kick are
  refused; leaving dissolves a party of two. A ping outside a party is refused with the
  server's words, inside it the other member hears it. A 20 XP kill gave each of two
  members 10; after the party ended the killer got 20 and the other none.
- **The server's criticals.** 33 hits at a 13 % chance: 3 criticals, each the server's
  roll ("its game rolled none"), and the shooter's game showed the critical's number on
  those hits only. A sneak attack on a target that did not detect the player is a critical
  with the sneak attack named; one on a target that detects it is refused. Not measured:
  two characters of different Luck side by side, and a weapon whose critical multiplier is 0.
- **The second death.** A player died three times in different places: each body fell
  where it stood, with the `forgotten` line for the earlier pose.
- **The name tag.** A player went through a door to an interior: its puppet and its tag
  were gone on the other screen.

Found by the check and fixed:

- **A godmode player died.** An NPC's hits took health off the player's stand-in on the
  server though its own game took none; the health check sent the server's health to the
  game (165, 101, 62, 30) and the stand-in ran out. `holdings::hurt_stand_in` takes none
  off a stand-in in `Game::online_gods`. After the fix: 32 hits, health full, no health sent.
- **A dead player was pulled back.** A body lying on other bodies was "in the air" for the
  authority check; its pull-back is told as a place to stand at, which the game takes as
  its respawn, so it stood up on a black screen while the server held it dead. A dead
  player is not pulled back (`Life::holds_dead`).
- **Y answered an invitation and opened the chat box** behind it. The chat does not open
  while a question is up. Escape and Enter close the box when the key came with no
  keyboard event (the agent bridge's keys).
- **The agent bridge's observe**: a player down on a server carries the respawn screen's
  lines (`player.down`); actors made in play (references from 0xFF000000) are actors, with
  health and `dead`; each other player has its puppet's reference on a client, so
  `look_at` and `control at` can aim at a player.

Left open: `walk_to` stops at a gate on its path even when the gate is open (walking
through by `move` and asking again goes on); the looks menu's Enter goes to the button
under the real mouse pointer, so a new character was not taken past it by the bridge, and
the attributes window in observe (§26.87) is still not seen live.

### 26.89 Damage numbers in the game's look (2026-12-10)

The owner asked for the numbers in the game's style: "Обычные попадания янтарные, крит -
красный". The hits dealt are now drawn in the HUD's own colour (amber, or what the settings
page set the HUD to), a critical in the HUD's hostile red (255, 67, 42), the damage taken in
a darker red (214, 48, 30) so it tells apart from a critical. The black outline gave way
to a halo of the number's own colour, dark, as the HUD's glow font stands out over the
world (`nvf_play::combat_text::pop_rgb`). Built on online/fct-players-0 (it is in batch 3;
p1-server has not the damage taken yet). Clippy only; the look awaits the batch build.

### 26.90 The log-in screen as a terminal (2026-12-10)

The owner asked for a better-looking log-in menu, "maybe as a terminal". The form of
§17.2 (`nvf_play::account_screen`) kept everything it does (fields, checks, keys, the
mouse, `AccountSubmit`, the test aid `NVF_PLAY_TEST_ACCOUNT`) and changed only how it is
drawn (numbered 26.90 on its branch `online/login-terminal-0`; a batch may renumber it).

- **The look** [design]: a terminal's screen drawn flat over the view darkened to 0.88, as
  `crate::terminal` draws one that has no monitor model: the 960 × 720 canvas where the
  flat terminal stands, the same glass (undercoat and the tinted background picture),
  font 5, the terminal colour and the scanlines. `terminal::screen` gained two public
  functions for that, `glass` and `scanlines`, cut out of its `spawn` unchanged.
- **The page**: three centred header lines (NVForever's own words: "NVFOREVER ONLINE",
  "ACCOUNT TERMINAL", then "LOG IN" or "NEW ACCOUNT"), a line saying what to type, a
  separator, the fields (`ACCOUNT:`, `PASSWORD:`, `AGAIN:`; a password shows at most 30
  stars), the buttons as a terminal's rows (`> Log in`), the keys in the dimmer green,
  and at the bottom the result line: `>` and the server's or the form's words, wrapped
  upwards when long.
- **What is chosen**: a field has the `>` prompt and a blinking block after its text (the
  terminal's 0.4 s); a button has the lit box with dark text of a terminal's chosen row,
  and the block then stands on the result line.
- **Typing out**: when the screen comes up, and when it changes between logging in and
  making an account, its text types out in reading order at 160 characters a second
  (about a second; rows not reached yet show nothing). The block waits until it is done.
- [design] The fills (separator, lit box, block) lie over the scanlines as on a terminal's
  screen; there by `GlobalZIndex` on the terminal's own camera, here by the order drawn,
  since this screen is one of the window's own nodes.
- Nothing is taken from the original's screens: the layout follows our own terminal
  menu's constants, the words are ours.

**Checked**: clippy (`nvf-play`, `--all-targets -D warnings`) only, by the batch rule; the
look itself has not been seen in a running game yet. **Left for the batch**: a client
joining a server with accounts on (the form up, typing, a refusal's words on the result
line, the pointer on fields and buttons), at the UI scale too.

### 26.91 The syncing screen: a progress bar and one's own background (2026-12-10)

The owner: "no Syncing screen: let there be a nice progress bar, with one's own picture
as the background". (Numbered on its branch `online/loading-screen-0`; the batch that
merges it may give it another number.) [design]

- **The look** (`nvf_play::online::sync_screen`, drawn where the old screen was: over the
  game and the HUD, under the loading screen): low in the middle a thin frame in the HUD's
  colour around 40 blocks, lit up to the progress; over it the step's words on the left
  and the percent on the right; under it the detail line (the server's files being
  fetched, as before). Without a picture the screen is black with the Swift Learner
  outlines in the middle, as it was; with one the picture covers the window (cropped
  evenly, never stretched) and its lower part is darkened so the bar reads on anything.
- **One's own picture**: `online-loading.png` beside the program, and every `.png` in the
  folder `online-loading` beside it (the next one each time the screen comes up);
  `NVF_ONLINE_LOADING_IMAGE` names another file or folder instead. PNG, 8 bits a
  channel, RGB or RGBA, up to 8192 a side (no JPEG: the engine carries no decoder for
  it, and none was added). A server's owner gives the players a picture with the build
  they hand out (the launcher's update carries it like any other file). Read only;
  a picture that cannot be read is said in the log and the black screen is shown.
- **The progress** (`SyncingProgress`, written by `client/syncing.rs` `sync_progress`
  from `progress_of`): steps reached, not a clock: the server's files checked (5%), a
  place being found (12%), the area loading (25%), the server's state of it waited for
  (55%), syncing (68%), the answer here (80%), the presence list whole (90%). The bar
  eases to a step, creeps up to 9% further so a long step is not a still picture, never
  goes back and never shows 100% before the screen comes down. While the server's files
  are fetched the bar is the bytes got of the total (`PluginSync::fetched`).
- **Not changed**: when the screen is up and comes down (`syncing`, `join_flow`), the
  loading screen over it during the trip (so of the steps the player mostly sees the
  first and the last three), the log lines `online syncing screen: up (Syncing...)` and
  `down`. New log line: `online syncing screen: background <file>`.
- **Checked**: clippy of `nvf-play` and `nvforever` only (batch testing); the new tests
  (`sync_screen`'s five, `the_bars_steps_rise_through_a_join`) were compiled by clippy,
  not run. Not seen on a screen yet: the batch's live check is the first look.

### 26.92 Batch 4: the three screens' first look; all of it on online/p1-server (2026-12-10)

The owner asked for everything not merged yet to go into `online/p1-server`, pushed, with a
test build. Merged as `online/batch-4`: batch 3 (§26.88, with all it holds) and the three
branches checked by clippy only: `online/fct-style-0` (§26.89), `online/login-terminal-0`
(§26.90), `online/loading-screen-0` (numbered 26.84 on its branch, 26.91 here; its code
notes follow). Every other `online/*` branch is an ancestor of this one, but for
`online/server-lean-0`, a work-in-progress commit that `server-lean-1` replaced (left out).

One release build, one live check [observed] (a server on port 27996, a real client in a
window driven over the agent bridge, its screenshots):

- **The log-in terminal**: the form comes up as §26.90 says, a wrong password's words
  (`wrong name or password`) and the form's own (`The two passwords differ.`) stand on the
  result line, the new-account page has its third field, a password shows as stars.
- **Found and fixed**: on a first join the syncing screen (z 150) lay over the log-in form
  (z 125) until its 30 s gave up, so a player saw the bar and no form (the old black
  syncing screen hid it the same way). The form is now drawn over it (z 160, under the
  pause menu's forms and the loading screen): the bar waits dimmed behind the terminal.
- **The syncing screen**: the picture named by `NVF_ONLINE_LOADING_IMAGE` covers the
  window with its lower part darkened, the bar and its words read over it ("Finding your
  place" 26 % while the form is up, "Settling in" 90 % after the log-in), then the game.
- **The damage numbers**: 9mm hits on a bighorner rose amber (`combat text: 13 on ...`), a
  rolled critical red (`Crit 29`, `combat text: 29 on FF006002 (critical)`).

Not seen: the damage taken's darker red (two spawned gunmen did not hit the player in the
time given); the form at another UI scale and under the mouse. Left open [observed]: a
client the server sends away after `login-seconds` (180 s at the form) starts again as a
game of its own, not at the main menu; a character that logs in dead and respawns showed
a black window in the bridge's screenshots until the next log-in (the log said `the
screen is back after the revive`; not followed up, and it may be the screenshot alone).

### 26.93 Combat sharing sent once, not once a player (2026-12-11, online/interest-0)

Measured with `NVF_NET_LOCK_STATS=1`, which now also prints what went out by kind of
message (`net sent by kind: ...`, a table action by its game and first byte) [observed]:
150 netbots on the 16 Mojave spots of §26.72, p1-server 5c18129f9, profile build. 7-12 MB/s
of the ~30 MB/s out was one message, social 18 (`Blows`, an NPC's melee hit shared). Each
player's game (the server's too, `share_npc_shots`) sent its shots, flights, blows and
blasts to each other player as its own table action, and a table action goes to everyone:
149 copies, each sent to all 150, three times over (`HIT_COPIES`).

Now that sharing goes once, to the table `ALL` (`u32::MAX`, nvf-play `online::social`), and
every game takes it as its own; anything else addressed so is dropped, and a server (no
player of its own) takes none of it, as before. Nothing else changes in the wire.

Same run after the change [observed, 8 windows, profile build]: work 160 -> 60 ms a frame
(p95 278 -> 77), 7.0 -> 16.8 fps, out 30 -> 7.8 MB/s, social 18 now 0.12 MB/s. What leads
now: the player states (1.6 MB/s, already by hearing, §P4), the actors' steps
(`player::step` 11.6 ms, `phys::npc_plan` 9.5), scripts 8.3, transform propagation 7.8.
Not checked yet: real clients (a blow seen by another player, an NPC's shot drawn).

### 26.94 Actors far from every player walk on the navmesh (2026-12-11, online/interest-0)

The server's physics holds 3 x 3 squares round each player (`phys::cells::RADIUS`, as a
game of one's own does round its player), and every walking actor in them was walked by
its character controller: with 150 players on 16 spots that is 165 squares and the
controller's shape casts were the frame's largest cost after §26.93 (`phys::npc_plan` 9.5
ms, `cast_shape` 9.3) [observed].

Now, on an online server, an actor that neither fights nor searches and has no player
within 4096 units in its own space walks on the navmesh walker, as the actors outside
the physics squares of a game of one's own do (`residents::far_from_players`); it takes
its body again once a player is within 3072 (the gap keeps one at the edge from getting
and losing its body every frame). The players' places come from `online::server::areas`
(`residents::SERVER_PLAYERS`). Nothing changes off a server.

Same 150-bot run [observed, profile build]: work 60 -> 50 ms a frame (p95 77 -> 59), 16.8 ->
20.2 fps; `npc_plan` 9.5 -> 6.5 ms, `cast_shape` 9.3 -> 3.2, `player::step` 11.6 -> 7.7.
Not checked yet with real clients: an actor seen walking at 3-4k units, and one walking
into a player's range (it takes its body where the walker left it).

### 26.95 A spread-out load test: 124 bots in 38 places, 20 of them in a fight (2026-12-11)

The owner's layout [observed, online/interest-0 ffef5f18e, profile build, 8 windows]: 20
bots at Quarry Junction in godmode (`admin <slot> on`, `god <slot> on`; the deathclaws and
the Black Mountain mutants fight them, 56 actors in the battle), groups of 2-10 in 13
Mojave places, 6 on the Strip, 6 in Freeside, 2 in Gomorrah, 22 alone across the map. One
spot a bot (`NVF_NETBOT_SPOTS`, the scratch `honest.py`). The bots do not hit back.

Work 154.5 ms a frame (p95 176), 6.5 fps, 4.2 GB, 1203 NPCs, 409 physics squares, 6.6 MB/s
out. The 150 bots on 16 spots of §26.94 took 50 ms with 334 NPCs and 165 squares: the cost
follows the places held and their actors, not the players. What leads: the actors'
controllers (`cast_shape` 37.6, `move_shape` 37.3, `npc_plan` 22.8, `phys::tick` 28.3),
scripts 32.8, `residents::drive` 29.3, `ai::think` 22.9, `ai::update_moved` 17.2,
`query_refresh` 13.9. The network is no longer among them.

### 26.96 The actors' controllers at 30 moves a second (2026-12-11, online/interest-0)

The server's frame is 1/30 s and its physics takes two steps in it, so each walking
actor's character controller ran twice a frame. On an online server the actors are now
moved every other physics step, over two steps' time (`nvf_play::phys::NPCS_HALF_RATE`,
`fnv_phys::PhysWorld::plan_move_over`; the controller already takes any step length, the
physics rate being a setting). The players' own characters and everything rapier steps
keep the world's 60. Test aid `NVF_SERVER_NPC_FULL_RATE` keeps every step, to compare.

The spread-out test of §26.95, same build with and without [observed, profile build]:
work 194 -> 140 ms a frame, 5.3 -> 7.0 fps; `phys::tick` 37.4 -> 16.8 ms, `query_refresh`
24.4 -> 11.9. (The run of §26.95 itself read 154 ms: a frame that long takes more
physics steps, so the same build reads 150-195 from run to run.)
Not checked yet with real clients: actors on stairs and in doorways at the longer step.

### 26.97 Where the "scripts" time went: triggers, and a refresh a body (2026-12-11)

New spans in the game's tick (`game::quest_scripts`, `game::ref_scripts`, `game::effects`,
`game::packages`), round the trigger test and the tick (`script::triggers`,
`script::game_tick`) and in the AI's update (`ai::update_high`, `ai::update_far`,
`ai::walk`) showed [observed, the spread-out test, 1203 actors, 409 physics squares]:

- **The scripts themselves cost nothing** (`script cost:` lines: about 5 ms a second in
  all). Of `script::run_scripts`' 31.7 ms a frame the tick was 11 and **the trigger test
  about 19**: every actor's capsule against every trigger volume of the loaded cells, a
  40-step search a box. Now a volume is passed over when the capsule is out of reach of
  the sphere that holds it (`TriggerShape::bound_radius`; the same answers):
  `script::triggers` 2.3 ms, `run_scripts` 12.6.
- **A broad-phase refresh for every body made or taken out**: an actor gets its
  character when it starts to walk and loses it when it stops, each marked the world
  dirty, and the next ray (the next actor's ground search) refreshed the whole broad
  phase: 683 refreshes in 10 s, ten a frame, a millisecond each. On an online server a
  character now comes and goes without the mark (`PhysWorld::set_lazy_characters`): the
  next step's own detection takes it, so a query in the same frame does not see a
  character just made (it had none before either) and passes over one taken out (rapier
  resolves a listed collider in the set and leaves out one gone). 139 refreshes in 10 s;
  `query_refresh` 10.2 -> 3.9 ms, `ai::walk` 8.0 -> 3.0. Test aid
  `NVF_SERVER_EAGER_BODIES` keeps the refreshes.
- Scripted references outside their players' own cells run their GameMode one tick in
  three, each in its turn (`Game::calm_script_ticks`; GetSecondsPassed reads the time
  since the script's own last run, so timers count the same). It saved about 3 ms, the
  scripts being cheap: `game::ref_scripts` 2.0 ms. `NVF_SERVER_CALM_SCRIPTS=1` turns it off.

The same test after all of it: work 137.7 -> 106.0 ms a frame (p95 153 -> 119), 7.2 -> 9.4
fps; from §26.95's start 194 -> 106. What leads now: `residents::drive` 21.4 (`ai::think`
15.4), `phys::tick` 15.2, `run_scripts` 12.6, `replicate` 8.2, `share_npcs` 6.5,
PostUpdate 6.4, and about 19 ms in systems with no span of their own.

### 26.98 Threads: what runs side by side, and what grew with the players (2026-12-11)

The owner's step 4: threads. What was tried and found on the spread-out test of §26.95
[observed, profile build; the same build reads 93-99 ms from run to run]:

- **Bevy's multithreaded executor for `Update`** (`NVF_PLAY_TEST_UPDATE_EXECUTOR=multi`):
  106.0 -> 107.5 ms, nothing. The long systems (the residents' AI, the physics step, the
  scripts, replication) each hold the game's state, the simulation or the collision
  world for writing, so the executor runs them in turn whatever it is.
- **Already on the compute pool**: the actors' moves (`player::move_npcs`,
  `PhysWorld::plan_move`, which only reads the world), detection's rays and its
  hostility asks (`detection.rs`), transform propagation.
- **Replication, each player's part at once** (`replication::host_side`): each player's
  own state of the stream (its shadow, what it was last sent, its poses) is taken out
  for the tick as a `GuestTick`, the parts are worked on the compute pool (they read
  the world and write only their own), then sent and put back in the players' order.
  Who of the drawn actors is dead is read once before, the game not being shared
  between threads; a sweep's list of changed references is made once, not once a
  player. `replication::replicate` 8.2 -> 2.1 ms. Test aid `NVF_SERVER_REPLICATE_SERIAL`
  does the parts in turn.
- **The AI and the scripts are not split by place**: `fnv_ai::Ai::step_actor` and the
  script VM take the whole `Game` for writing for every actor (awareness, packages,
  values, quests, globals), and the mover writes the collision world. Places side by
  side need that state split by place first [design: weeks of work; not started].

What the spans showed beside it, each growing with the players or the actors, and cut:

- `share_npcs` asked every actor every frame whether it would attack a player
  (`Game::would_attack`, 4.4 of its 6.3 ms): asked `HEALTH_EVERY` (0.25 s) apart now and
  kept between; who fights a player is still read every frame. 6.3 -> 3.4 ms. The list
  of what each drawn actor wears, made every frame and thrown away, is no longer made.
- `residents::simulated` walked every player's area for every resident (124 areas,
  2300 residents a frame): the areas are one set now (`Streamer::online_index`, set
  with `online_areas`), and the AI's loaded area takes them one a space
  (`AreaIndex::merged`; `LoadedArea::holds` says the same). `ai::process_levels`
  3.6 -> 1.3 ms.
- The loaded actors' abilities and worn enchantments were looked over every tick
  (`Game::sync_loaded_actor_effects`, 4.2 ms): on an online server one tick in
  `Game::calm_script_ticks`, the players' own every tick
  (`sync_loaded_actor_effects_tick`); an actor a script asks about is still brought up
  to date at once. 4.2 -> 2.2 ms. [design: an enchanted thing put on an NPC takes hold up
  to two ticks later.]

The test after all of it: work 106.0 -> 92.6 and 98.8 ms a frame in two runs (p95 126 and
121), 9.4 -> 11.0 and 10.2 fps; from §26.95's start 194 -> about 95. What leads now:
`residents::drive` 19-22 (`ai::update_high` 10-12), `phys::tick` 16, `run_scripts` 10.5
(the package scan 3.1: about 8 ms every 0.25 s), PostUpdate 6.5, `share_npcs` 3.4.

**Open, seen once**: one run of the same build (bots joined 2.9 s into a start's loading
screen that then stayed up 43 s; 363 cells and 388 residents drawn under it, 9260 files
read) held 17.9 GB for the whole run, not 4.2, and its frame was 127 ms. A run with the
bots in 0.4 s into the start (start 17 s, 385 residents under the screen) held 4.4 GB,
and two more runs 4.2. Not explained; the start with players already in is where to look.

### 26.99 The branch on a players' build: bots and two real clients (2026-12-11)

A `--release` build of 9c1eeeb5c for the owner to play before anything goes further (the
test folder and `NVForever-online-test-9c1eeeb5c.zip`; the old exes kept as
`*.old-5c18129f9`). What was run on it [observed]:

- The spread-out test of §26.95 without the profiler: work 85.7 ms a frame (p95 100.5),
  11.8 fps, all 124 bots playing, no panic.
- Two windowed clients over the agent bridge (§26.81). Joined and synced (0.13 s: 195
  changes of the area and 36 NPCs). The server's `restart`: both waited and were back by
  themselves 13 s later, their characters asked for again; they logged in 2 s before the
  start's loading screen went down, and memory stayed 1.55 GB (the case of §26.98's open
  finding, not seen here).
- The same with 10 netbots standing round one client, so 12 players and each player's
  part of replication on the pool (`PARALLEL_PLAYERS` is 8; one or two players never take
  that way). The client listed the 10 bots and drew them with their name tags. Raiders
  and cazadors spawned at the bots fought them and the Powder Gangers there: the client
  logged 18 `shot(s) of another game drawn here` (an NPC's shots reach a real client by
  the table `ALL`, §26.93), and its own shot went `to 11 other player(s) (1 sends)`. A
  gate it closed and opened was closed and opened for everyone. Through the door into
  Doc Mitchell's house: synced there in 0.13 s (28 changes, 1 NPC), and the two clients
  saw each other inside, name tag drawn. Server work 11-19 ms a frame at 30 fps; no
  panic, and no error or warning the build before did not also write.

Not looked at, left for the owner's play: an NPC's blow drawn for a second player (it has
no log line), NPCs on stairs and in doorways at 30 controller moves a second, actors
3-4 thousand units away taking their bodies back as a player comes near.

A note for the next live kit: a kit's database that already holds `NetBot<n>` accounts
under another password leaves the server's own `bots` not logged in ("that name is
taken", then "wrong name or password"); `netbot.exe` run by hand with `NVF_NETBOT_NAME`
and `NVF_NETBOT_PASSWORD` of its own gets round it, and such bots are judged as players
(their circle at one height is refused as a move in the air, which is the bots' doing).

### 26.100 AI levels of detail: what a server does less of for calm actors (2026-12-11)

The owner's next step after §26.98: full AI, physics and hit volumes only where a player
is near or there is a fight, something simpler elsewhere. What the spread-out test of
§26.95 holds [observed, a counter in the AI step, since removed]: of about 540 living
actors in the high process some 300 have no player within 4096 units (285 of them calm,
30 with a body); about 190 actors have a body (the 3 x 3 squares round each player), 150
of them calm; about 1290 agents are calm, 800-880 of them with no player near. The AI
step of an actor in a fight costs 104-137 µs, of a calm one about 10.

**Not done: taking the body from calm actors near players.** `detection::measure` walks
the body entities (the rig, its transform), so an actor without one neither notices
anybody nor is noticed [observed in the code]. Detection reaches 2500 units (5000
outdoors), so every actor a player can meet needs its body. And a server sends no poses
or idles: each player's game animates its own copies, so a server's bones matter only
for the hit volumes its own actors' shots and blows are tried against.

What a server does now, each with a test aid to set or switch it off:

- **Far calm actors think when owed about a second** (`fnv_ai::Ai::unwatched`,
  `far_seconds`; `residents::SERVER_FAR_SECONDS` 1.0, `NVF_SERVER_FAR_SECONDS`, 0 off). A
  calm actor the server draws no body for, with no player within 4096 units of it (back
  under 3072; looked over twice a second), waits at its calm turn until it is owed
  0.75-1.25 of that time (`far_wait`, each actor its own share so they do not all fall
  on one frame), then is updated for all of it: the navmesh walker passes corners and
  stops at doors over a long step as over a short one. One with a body keeps every calm
  turn: its body is drawn where its walker is, and would be put a second's walk on.
- **Shown on its way between two updates** (`residents::Shown`, `Core::show_undrawn`,
  read by `Residents::simulated_undrawn`). The players are sent such an actor's place
  about three times a second while it walks; sent where its walker is, it would stand
  for a second and then be a step on. It is sent on the straight way from where it was
  shown to where its walker put it, over the time that step took at its speed, so one
  update late; a jump (a door, a script's move, `nav::JUMP_STEP`) is shown at once.
- **Calm actors' bones one frame in 12** (`locomotion::PoseRest`,
  `SERVER_POSE_FRAMES`, `NVF_SERVER_POSE_FRAMES`, 1 off): the clips are still chosen and
  moved on every frame, only the sampling into the bones waits, each actor on a frame
  of its own. An actor that is not calm (alert, in a fight, searching) is sampled every
  frame as before. [design: a calm actor's hit volumes are up to 0.4 s old on a server
  running at 30 frames; a clip's wrap may be missed on a frame not sampled.]
- **At most two controller moves a frame** (`nvf_play::phys::NPC_MOVES_A_FRAME`,
  `npc_move_steps`; `SERVER_NPC_MOVES`, `NVF_SERVER_NPC_MOVES`, 0 off). A frame that
  holds several physics steps (a server behind its rate holds three to five) moved
  every actor's controller in every other step; now in at most two of them, each for
  its share of the frame's time. One move a frame was faster still (82.5 against 88.9
  ms then) but the drawn walkers' stops of more than 3 frames went from 240-346 to 1526,
  so two it is.
- **A standing body's transform is not written** (`nav::show_actor`): it was set every
  frame to the same place, which marked the body changed and had transform propagation
  redo all its bones.
- **No hellos, chatter or talks without a player of its own** (`fnv_ai::Ai::social`
  returns early on a server): the list it made over all 2300 agents every frame for them
  was 2.4-2.7 ms, and its summary read 0 hellos, 0 conversations.

**Measured** on the spread-out test (124 bots in 38 places, 170 s, profile build, 0
panics in every run) [observed]: before any of it 100.2 and 93.9 ms a frame in two runs;
with all of it 81.9 and 82.4 ms (p95 100.1 and 97.3), 12.1 and 11.9 fps; the same build
with the three aids off (the last two points have none) 88.6 ms (p95 105.7), 11.1 fps.
By span, on against off: `phys::tick` 12.2-12.4 against 15.6 (`npc_plan` 5.8-6.0 against
8.6), `ai::update_high` 9.5-10.0 against 11.1, transform propagation 8.4-8.6 against
10.3, `locomotion::drive` under the table against 1.8. The drawn walkers' stops of more
than 3 frames: 313 and 285 against 304. The exit line (`levels summary`): 2.4 million
calm updates left out, 0.49 million of them the far wait's, 795 far actors at the end.
From §26.95's start: 194 -> about 82 ms.

**Checked with a real client** over the agent bridge [observed, the profile build]:
- Actors in the next cell (4700-5200 units, bodies on the server) walk the same with the
  far wait on and off (the client's drawn places sampled ten times a second).
- An actor two cells away, so without a body on the server and on the far wait
  (`levels summary`: 16 such at the end, 73 thousand updates left out in 16 minutes): a
  Goodsprings settler wandering 5100 units from the player. The client heard its place
  every 0.34 s, 25-35 units on each time, and drew it 8-12 units every tenth of a second
  with no stop inside a walk and no put-on (`NVF_ONLINE_NPC_TRACE`), as it drew the
  settlers with a body.
- A shot at a calm bighorner 500 units away hit (60 -> 48), the server's detection put
  it in combat with the player (`Alert → Combat: detects Player`) and its AI chose to
  flee. In another run a cazador found the player, killed it, and the respawn worked.

**Not done, the next of the same kind**: the residents' scans that run every frame
whatever the actors do (`process_levels`, `switch_navmeshes`, `tell_note`,
`door_presence`, `keep_apart`: 1.0-1.5 ms each); effects and trigger tests rarer for far
actors (about 1 ms each); the fight itself (7.5 ms for some 55 actors: the obstacle
casts of a controller walk, path searches that fail every time); the physics query
refresh (3.4 ms).

Seen beside it, not looked into: a new account's character held the start kit twice
(2 pistols, 400 rounds, 1100 caps with the daily 100); `/god` is kept with the account
and toggles, and turned on while the player is down it leaves the player unable to
move until it joins again; the bridge's `observe` lists the 3 x 3 cells and the
persistent references only, so an actor two cells away is followed with
`NVF_ONLINE_NPC_TRACE=<hex references>` on the client instead; a new account on a fresh
server needs `--register`.
### 26.101 A dead player's bag: walked through, gone sooner (2026-12-11)

The owner: the bags that fall from a player at its death should have no collision and
should go with time. Branch `online/death-bag-0` (from `online/p1-server` at §26.92),
checked by clippy only; not built, not seen in a game: for the next batch. No message,
packet, database or save format changes.

- **No collision** [design]. `nvf_play::phys::set_walked_through` names base forms whose
  references made at run time get no collision bodies (`PhysState::add_created` returns
  before the model is read); an online game (server and players alike, `OnlinePlugin`)
  names the bag, `life::BODY`. Players, NPCs and shots pass through it. It is still
  opened: the crosshair finds a reference without collision by its drawn bounds
  (`activate::pick`). Duffle bags the data places are not touched (their collision comes
  with their cell), and a game that is not online names nothing.
- **Where it lies.** Without a body the bag does not fall, so the server places it on the
  ground under the dead player (`authority::floor_below` in the player's physics space);
  where the server has no collision loaded, or over water, at the feet as before.
- **Gone with time.** `corpse-minutes` (server.ini `[upkeep]`, `--corpse-minutes`) is the
  setting, as before; its default is now 10 minutes, not 30. A bag with nothing in it goes
  after a minute (`life::EMPTY_AFTER`), whenever it is emptied.
- **Bags of an earlier run.** The database keeps a bag over a restart (`server::placed`,
  §26.46), but the server counted only those of its own run, so such a bag stood for ever.
  Every 10 s the server now takes up any run-time reference of the bag's base it does not
  count, from that moment (`life: body ... stood before this start`). A duffle bag of that
  base an admin or a script places goes the same way: a box meant to stay is another
  container.

For the batch's live check: a death's bag walked through by a player and an NPC and
opened under the crosshair; a death in a jump (the bag on the ground); `corpse-minutes
0.5` (the bag gone on the other players' screens too); an emptied bag gone within a
minute; a restart with a bag standing, gone after the setting.
### 26.102 The log-in form: a terminal's style, not the game's terminal; no bar under it (2026-12-11)

The owner, on seeing §26.90 in the batch 4 build: "not the gameplay terminal, just that
style", and "while the terminal window is up there is a loading bar standing still under
it, it should not be there" (numbered 26.93 on its branch `online/login-style-0`; a batch
may renumber it).

- **The form** (`nvf_play::account_screen`, drawing only; fields, checks, keys, pointer,
  `AccountSubmit` and the test aid as before) [design]: an ordinary form in the terminal's
  look instead of a copy of the terminal menu. A framed panel 720 units wide in the
  middle of the view (at any UI scale), the terminal's glass stretched to it
  (`terminal::screen::glass_sized`), font 5, the terminal colour, the scanlines at the
  terminal canvas's pitch (clipped by the panel). On it: a lit title bar ("NVFOREVER
  ONLINE" left, "LOG IN" or "NEW ACCOUNT" right, dark on the fill), a line saying what
  to give, the fields as labelled boxes (the one chosen: bright label and edge, a
  blinking block after its text; a password shows at most 26 stars), the buttons as
  boxes (the first across the panel, the other two side by side; the one chosen filled
  with dark text), three lines kept for the server's or the form's words, the keys in the
  dimmer green. Gone: the `>` rows, the result line, the three centred header lines and
  the typing out.
- The view behind is dimmed to 0.5 (was 0.88), so the syncing screen's picture (§26.91)
  stays seen around the form.
- **No bar under the form** (`nvf_play::online::sync_screen`): while the form is up the
  syncing screen draws its background only (no bar, words, percent, detail line, lower
  darkening or outlines), and the bar's easing waits, so it starts from where it was once
  the player has logged in.

**Checked**: clippy (`nvf-play`, `--all-targets -D warnings`) only, by the batch rule; not
seen in a running game. **Left for the batch**: the form on a first join with and without
a background picture, the pointer on the boxes, a refusal's words, the bar coming back
after the log-in.
### 26.103 A player's respawn: a two-minute wait, at the nearest point a plugin places (2026-12-11)

The owner: "я бы хотел поменять систему респавна, во первых кд - 2 минуты. Спавны нужно
раставить по миру, я могу сделать это в esp. Когда умираешь то спавнишься на ближайшую."
Before: a 5 s wait in the code, the points a list in `--spawn-points` only, and a dead
player chose among them with Jump (§11.1, P7). Branch `online/respawn-points-0`, protocol
191. Checked with clippy only (nvf-net, nvforever); not built, not seen in a game: it
waits for a batch. The section's number is the branch's own (a batch may renumber).

- **The wait** is the server's: `respawn-seconds` in server.ini (`--respawn-seconds`, 120
  by default, 0 for none). `Life::Body` tells it to the dead player's game (`wait`), whose
  downed screen counts it down; the server keeps it too (`life::lives_server`: a
  `Life::Respawn` heard earlier than the wait less 2 s of slack is refused and logged), so
  a changed client gains nothing.
- **The points** are placed by the owner in a plugin of its own, found by Editor ID and
  never by FormID, as the bank's terminals are (§26.59): every placed reference whose own
  Editor ID, or its base's, starts with `NVFRespawn` (`life::ESP_POINT`, any case) is a
  spawn point; the player comes back at its position, facing its heading. One marked
  Initially Disabled is left out. The name the downed screen shows is the Editor ID after
  the prefix, `_` read as a space (`NVFRespawnGoodsprings`: "Goodsprings"), else the
  cell's. The lines of `--spawn-points` are still read and count the same. The server
  logs each one at start (`life: spawn point ... of a plugin`) and the total. Only the
  server needs the plugin for this: a client is sent a place, not a reference.
- **The nearest** (`life::nearest`) [design]: the nearest point of the place the player
  fell in (the same worldspace, or the same interior cell). With none there, the way out
  through the load doors (`fnv_game::quest_targets::DoorGraph`), the fewest doors first:
  the nearest point of the first place that has any, measured from where its door lets
  out, so a player that fell in a building or a cave comes back at the point nearest its
  door outdoors, and one that fell on the Strip with no point there at the nearest to its
  gate. With no way to any, the list's first point. Only that one point is offered and
  used: the choice among several (Jump) is gone, and `Life::Respawn`'s choice is no longer
  read.
- **With no spawn point at all** the player comes back where it fell, as before: never at
  the server's start place (§20).

For the batch's live check: a plugin with two `NVFRespawn*` XMarkerHeadings in the Mojave
and one in an interior; the start line counts them; a death outdoors comes back at the
nearer one after `Respawn in 120` runs out; a death in a building with no point comes
back at the one nearest its door; `respawn-seconds = 10` in server.ini is told and kept;
Activate pressed early does nothing. Not known [hypothesis]: a player that leaves while
dead and logs in again is found dead anew by the server (§26.92's "logs in dead"), which
would start the wait over; to be seen in the same check.
### 26.104 Houses the players own: the property, its door, its price and its upkeep (2026-12-11)

The owner, 2026-12-08: "property for the players: houses on the map, the door bought, only
the owner and its party or guests come in", and 2026-12-11, the start: the housing
design's stages H1 (the property) and H2 (houses on the map), with one house a character,
upkeep each week, seven days' grace, then the house's things in a lost and found for
thirty days, and guests who take nothing out of its containers. The hotel's rooms (H3) are
later. Branch `online/housing-0` (from `online/p1-server` 5c18129f9; protocol 191, schema
14). [design] throughout; clippy and the unit tests only, no build and no live check
(batch testing): what a batch must look at is listed at the end.

**The houses** (`online::server::housing`) are named in a file of their own, as the events
are: server.toml's `housing = 'server/housing.toml'` (`--housing`; the template
`tools/online/housing.toml`). A `[name]` table a house: `door` (the door outside, a
teleport door), `doors` (every other door into the cell), `cell`, `name`, `price`,
`upkeep`; the table `[housing]` is the rules (`max-houses` 1, `upkeep-days` 7,
`prepay-periods` 4, `grace-days` 7, `lost-days` 30, `sell-refund` 50, `max-guests` 16,
`guests-take` off). No house is named by default: the owner picks the cells (an interior
with no quest and nobody living in it).

**The property** is kept in three tables (`nvf_store`, schema 14): `property` (a row while
the house has an owner: the house's name in the file, the owner's public id, since when,
paid until when), `property_access` (its guests) and `property_log` (bought, paid, sold,
lost, invited, removed, the operator's changes); `property_lost` says until when a
character's lost and found is kept. They are read once, with the database
(`characters`), and written by `Op::Property` at each change. A house the file no longer
names keeps its row (a warning at the start).

**The door.** A house's door outside is shut by a lock only a key opens (level 255, no
key), as an event's dungeon is (§26.32); the door inside gets a lock of its own, open, so
nobody is ever shut in. The locks are set again each round if anything changed them. No
key is an item (nothing to drop, sell or copy): the server tells each player which of
those doors it lets it through (`repl::House::Doors`, reliable item kind 17, sent when the
list changes and once to a new session), the player's game passes such a door though its
lock stays shut (`fnv_sim::World::set_granted_doors`, read by `World::activate` and by the
prompt, which shows it as an open door), and the server judges every passage itself:
`housing::door_rule` is asked by the change of place's check (`authority`, before
`checks::passable`) and by the door's own (`checks::door`). A player's game that passes a
door it was not let through is put back as for any locked door.

Who comes in (`housing::may_enter`): the owner; a guest on its list (`/house invite`) or a
member of its party (§26.84), while the owner is in the house or within 1500 units of its
door; an admin. Once a second the server looks at who is inside each house: one who may
not be there is put outside by the door (as an event's closing does), at once when it
never came in rightly (a log-in inside, a house sold or lost) or 60 s after the owner left
for a guest who did, with a notice first. A player who comes within 600 units of a house's
door is told once whose it is, or its price.

**Buying** is `/house buy` at the door. The price is taken from the character as one
operation (`ops::take_player`, kind `house-buy`), then the property's row is written (the
same batch of the store's thread; not one transaction with the caps: a crash between the
two keeps the caps taken and no house, which the operator's `house give` mends), the
containers the plugins placed in the cell are emptied (kept as operation `house-clear`),
and the cell never resets while it has an owner: `fnv_sim::World::set_kept_cells`, which
`fnv_game::Game::cell_never_resets` reads first, so neither the cell's own reset nor the
per-object respawn (§26.28) touches it. What lies on the floor is left as it is.

**Upkeep** runs on real time: a house is paid until a time; `/house pay [periods]` adds
periods (as many as bring it up to date by default, never more than `prepay-periods`
ahead). Not paid, the house is in grace (`grace-days`: the door still opens, the owner is
told as it logs in and at the door), then free again. A house lost, sold (`/house sell`,
`sell-refund` percent back) or taken by the operator gives what its containers hold, one
operation a container, to the owner's **lost and found**: a vault of the bank's kind
(`Holder::Vault` of the bank named `NVFLostAndFound`), so it is kept, read and shown to
the operator as the bank's vaults are and the units keep their condition and mods.
`/house claim` gives it back whole, anywhere; after `lost-days` it goes.

**Guests take nothing**: a take from a container in a house with an owner is refused for
anyone but the owner and admins (`housing::take_rule`, in `stash` before the vault's
rule), with a notice; a put is taken.

The players' words are notices in each player's language (`house.*` in
`tools/online/lang`, English and Russian). The operator's: `houses`, `house info|evict|log
<name>`, `house give <name> <player>`, `house paid <name> <days>` (the paid time set to
that many days from now, negative for the past: the way to see the grace and the loss in
a check).

Decided here, the design's open questions the owner did not answer: a house is bought and
kept by upkeep (not rented); one house a character (not an account); friends come in only
with the owner there (trusted guests and co-owners are not built: the `role` column is
there for them); a guest's things put in a container are the owner's to take; `/house
claim` works anywhere (no mailbox yet); nothing is said of PvP inside or of a house as a
place to respawn.

Not done: the containers' and beds' authored ownership (a container an NPC owns still
reads as stolen from in a player's game: pick houses without owned containers, or the next
step lifts it), the items on the floor at the purchase, the server's window and status
line, Lua's events and hooks, an unlock of a house's doors when it is taken out of the
file (its doors stay shut: unlock them with `run` before removing it).

For the batch's live check: a house named in the file starts (`housing: <name> ...`); a
stranger and a netbot with a script do not pass its door, and the prompt says locked;
`/house buy` takes the caps and the door then opens for the owner alone; things put in a
container are there after a restart; a party member passes with the owner at the door and
is put outside 60 s after the owner logs out; a guest's take is refused; `house paid
<name> -8` loses the house at the next round and `/house claim` gives the things back.

Houses to try (2026-12-11, the owner: "найди сам кандидатов"). `[observed]` in the owner's
FalloutNV.esm: every house inside Goodsprings and Novac with no actor placed in it is still
the place of a sleep or sandbox package (GSHouseInterior03: Easy Pete and a settler;
NovacGenericHouse01/02: Novac settlers), and the others belong to a faction or an NPC. The
template therefore lists three cells nobody lives in, owns or is sent to, each with one
door: the abandoned shack east of Goodsprings, the wind farm's maintenance shack north-east
of Novac, and Harper's Shack. A house in town needs its sleepers moved first (a plugin).
### 26.105 Bankers: an NPC opens the bank, with a greeting and the vault (2026-12-11)

Branch `online/bank-3` from `online/p1-server` 5c18129f9. Protocol 191 (two server
messages); no schema step. No build of its own: it waits for the next batch build (the
owner's word, 2026-12-11).

**Who is a banker** [design: the owner's "bankers, with a line"]. An actor (NPC or
creature) of the world is a banker when:
- its reference's or base's Editor ID starts with `NVFBanker` (`bank::ESP_BANKER`):
  `NVFBanker<Bank>` banks at `NVFBankVault<Bank>`; the plugin's own base, plain
  `NVFBanker`, banks at its cell's bank;
- `[bank] bankers` names its Editor ID (a reference's, or a base's: then every reference
  of that base), `=<bank>` after it naming the bank, else its cell's bank;
- an admin made it one: `bank banker <actor> [bank]` (its number, an Editor ID with one
  reference, or `@<player>`: the actor nearest that player), kept in the database's meta
  `bank-bankers`; `bank banker-remove <number>`, `bank bankers` lists them all.

A cell's bank is `NVFBankVault` and the cell's Editor ID with its first letter upper case
(cell `banknovac` banks at `NVFBankVaultBanknovac`), so one base placed in three bank
cells makes three banks without a rename. The bank's name on its screen: `[bank]
bank-names` (`<bank>=<name>`), else the cell's own name (a bank of a cell), else `[bank]
name`. With `[bank] banker-cell-vaults` (on by default), a container of `vault-base`'s
base (the game's empty safe) in a banker's cell is that bank's vault (§26.83), when the
cell's bankers are of one bank.

**What the player sees.** A talk with a banker is not run: the server runs the talks of
actors that are not the masters' (§5.1), and one with a banker becomes the bank's screen
instead (`nvf_play::online::progress`, `OnlineProgress::bankers`): the server tells the
player's game to open it (`repl::Term::Show`), and the game shows it as a server's
terminal (§26.59) on that actor. A master's actor (a vendor made a banker) still talks
in the player's own game, where its conversation and barter stay; beside it the chat's
`/bank` opens the bank (the nearest banker within reach). I chose the terminal's screen
over a line in a conversation: the server already makes those pages and their
operations, and a master's vendor keeps its own talk untouched.

The screen's main page: the bank's name over it, the banker's greeting as its first line
(`bank.greeting`, or the bank's own in a language file's `[bank.greetings] <bank> =
"..."`, `{player}` and `{bank}` filled in; our own words: "Welcome to {bank}, {player}.
How can I help?" / «Добро пожаловать в {bank}, {player}. Чем могу помочь?»; a text, not
a voice), the terminal's rows, and **Vault** before Exit. Vault closes the screen and
opens the player's vault at that bank: the bank's vault container nearest the banker in
its space (`repl::Term::OpenContainer`), a stash as §26.83's, whose takes and puts are
within reach when the banker is (`Stashes::by_banker`). No vault there: the page says
so. A server's closing page (page 0, empty) now closes the player's screen.

**Checks**, on the talk and on every command: the banker stands in the world, is not
dead (the bank is closed until it respawns, `bank.banker-dead`), not in combat
(`bank.banker-busy`), within `remote_talk::REACH` of the player in one space
(`bank.banker-far`); the player not in combat (`no-combat`); the terminal's serial and
rate rules (§26.46, `GAP`).

**The plugin**: `bank plugin` also writes the base `NVFBanker` (NPC_), a copy of the
game's `VFSAtomicWranglerCashier` [observed: 0x00158616 "Cashier"] named "Banker",
without its factions (SNAM), packages (PKID) and script (SCRI) [documented: schemas/fnv
NPC_]: its look, voice type and clothes are the cashier's; no conversation names it. An
NVFOnlineBank.esp already there is never written over: `bank plugin --update` writes
`NVFOnlineBank.new.esp` beside it, whose terminal and vault keep their numbers (800,
801) and whose banker is 802; a plugin of the owner's that has it as a master keeps its
references when the new file takes the old one's place.

**The owner's bank.esp** [observed, read only, 2026-12-11]: three interior cells (`bank`
"Goodsprings Bank", `banknovac` "Novac Bank", `bankfreeside`), an NPC `bankcashier`
"Cashier" placed once in each (twice in Goodsprings), guards, and one of the game's
safes (`LootSafeEmpty`) in each cell. `[bank] bankers = ["bankcashier"]` makes every
cashier a banker of its cell's bank and each cell's safe that bank's vault, the file
unchanged.

**Tests**: `a_bankers_bank_comes_from_its_editor_id_or_its_cell`,
`one_bankers_bank_is_each_players_own_vault` (bank.rs),
`a_banker_dead_fighting_gone_or_far_is_refused`, `a_bankers_page_greets_and_offers_the_vault`
(terminals.rs), the protocol's term round trip; smoke `online-bank`: an actor made a
banker, `/bank` from two bots, the greeting, the vault's row, a take, the other's vault
empty.

**GECK, a banker of your own**: load FalloutNV.esm and NVFOnlineBank.esp (with the
banker's base: `bank plugin`, or `--update`), make your plugin active, place
`NVFBanker` (Actors → NPC) where the bank is; give its reference the Editor ID
`NVFBankerPrimm` to bank at `NVFBankVaultPrimm` (or leave it: its cell's bank). Or make
any NPC of your plugin a banker by naming it in `[bank] bankers`.

### 26.106 Batch 5: the bag, the log-in form, respawn points, houses and bankers together (2026-12-11)

`online/batch-5` is `online/p1-server` 8de8f8a3d with `online/death-bag-0` (§26.101),
`online/login-style-0` (§26.102), `online/respawn-points-0` (§26.103), `online/housing-0`
(§26.104) and `online/bank-3` (§26.105) merged. Their notes were numbered 26.93, 26.93, 26.94,
26.93 and 26.100 on their branches. Three of them took protocol 191: here 191 is the respawn
wait, 192 the houses, 193 the bankers (`net::VERSION` 193; golden packets rewritten). Where
the bag's and the respawn's branches differed, `corpse-minutes` is 10 (§26.101).

One `--release` build, one live check [observed] (the server, two real clients driven
through the agent bridge, the owner's `bank.esp`, `[bank] bankers = ["bankcashier"]`, the
housing template):

- **Bag** (§26.101): a player walked into a dead player's bag and stood 7 units from its
  centre; emptied, it went after a minute (`placed: ... gone`); bodies an earlier run left
  were counted from the start and went.
- **Log-in form** (§26.102): the form in a terminal's style over the dimmed picture, no bar
  under it; name, password and submit logged in.
- **Respawn** (§26.103): "Respawn in 117 / at Goodsprings mailbox"; E before the wait ended
  did nothing; after it the player came back with the kit. A point in another cell (a
  house's door; an actor inside an interior) was offered and taken. No plugin with
  `NVFRespawn*` references was at hand: the points were lines of `--spawn-points`
  (`0 of plugins by NVFRespawn*` in the log), so the Editor ID path is not checked live.
- **Houses** (§26.104): the three template houses load; `/house buy` at the Abandoned
  Shack's door took 2000 caps; a player who is no admin met "This lock requires a key",
  and came in after `/house invite`; the house and its guest were there after two restarts.
  An admin passes any house's door (the template says so).
- **Bankers** (§26.105): the four `bankcashier` references of `bank.esp` are bankers; a talk
  with one opens the bank's screen with the greeting and the Vault row; Vault opens the
  cell's safe as the player's vault (5 Stimpaks stored were there after a restart). A
  master's cashier made a banker with `bank banker` keeps its talk, `/bank` beside it opens
  the bank; outdoors "This bank has no vault here."; it kept its number over a restart.
- **Damage taken** (§26.89): "-31" in red under the crosshair when a cazador hit the player.
- **Not checked again**: a far actor walking (§26.100): the settler of that check stood
  still in this world, heard once a second; the code is as it was checked there.

Findings, not fixed:

- A client started with `--account` that gives up waiting for a restarting server (120 s)
  cannot hand over to the main menu: the new run keeps `--account` without `--join` and
  ends with a usage error ("staying"). The log-in form's path is not affected.
- `run on <player> player.kill` does nothing to a player; `player.damageactorvalue health`
  kills it.
- A listed spawn point where something hostile stands (the kit's cazador at the mailbox)
  kills a player again and again as it comes back: no grace after a respawn.

### 26.107 A banker with nothing to say to a guest still opens the bank (2026-12-12)

The owner's test of the batch-5 build: "the talk does not start at the cashiers". The
server had the four bankers; the player's game logged `activate ... Cashier: nothing to do
(name only)`. A guest is offered a talk only with an actor whose conversation has a
service for it (`fnv_game::Game::guest_can_talk`), and on a server with `server-quests =
'own'` the quest of the cashier's lines does not run, so E did nothing and no
`TalkStart` reached the server. The live check of §26.106 ran every quest, where the same
cashier talks.

Now the server names its bankers with its terminals (`Term::Remote`, no new message, the
protocol stays 193), and a player's game offers Talk on such an actor that has nothing of
its own to say; E opens the server's screen (`nvf_play::activate::SERVER_TALKERS`, taken by
`terminal::remote_shown`), whose first ask the server checks as before (alive, within
reach, not fighting). An actor with a talk of its own (a master's merchant made a banker)
keeps it, `/bank` beside it as before. [observed] with `--server-quests own` and
`bank.esp`: Talk on the Novac bank's cashier, "the server's screen (nothing of its own to
say to a guest)", the bank's page with the greeting. A server and its players need this
build together: an older game is not offered the talk.

### 26.108 A walking actor stood for a step: its walk broke off on the players' screens (2026-12-12, online/npc-walk-0)

The owner's report on batch 5: "NPCs jerk, as if their walk animation breaks off, and they
move in small steps". Found in the code [observed in the code; not run]: it is §26.96's
30 moves a second met with how a character is drawn between steps.

- A character is drawn between its feet before and after the last physics step, by the
  time gone towards the next (`PhysState::npc_drawn_feet`, `draw_alpha`). Since §26.96 a
  server's actors are moved in every other step, for two steps' time, and the step
  between set "before" to "after": so the drawn feet went the whole double step within
  the step of the move and stood for the next.
- A server's frame (1/30 s) is two steps, but by the clock it is one, two or three. A
  frame that ended on a step without a move drew the actor exactly where the frame before
  had: `residents` took it as not moving, `nav::show_actor` gave its locomotion no speed,
  and `online::server::world::share_npcs` sent its state without `npc_flag::MOVING`. A
  player's game draws the walk clip only between states that say moving
  (`NpcTrack::pose`), so for a tenth of a second the actor slid on its idle and its walk
  started again. The places sent were uneven too: up to a double step (5 units of a 15-unit
  walk between two states) on or back by where in a step the frame ended.
- The same stand made `residents::hop_or_obstacle` read a walker as walking into
  something (no move since "before") on those frames, and look for an obstacle to jump.

Now the step without a move leaves "before" and "after" as they are, and the body is drawn
on its way over the time its last move was for (`nvf_play::phys::NpcMoved`,
`PhysState::npc_draw_alpha`: the steps since the move and the share of the next, over the
move's time). The walked-into measure takes the move's time too. Where every step moves
the actors (every game but an online server) the share is `draw_alpha` as before. A long
frame's fewer, longer moves (§26.100, at most two a frame) are drawn the same way, never
past the move's end.

Checked: clippy, and `phys::tests` (`an_actor_moved_every_other_step_is_drawn_on_its_way_over_both`)
passes. **For the batch's live check**: a walking actor near a player with
`NVF_ONLINE_NPC_TRACE=<ref>` on the client: every state heard while it walks says moving,
and no "placed, not walked" line; on the server no state of a walking actor without
`MOVING`. To tell it apart on batch 5's build: `NVF_SERVER_NPC_FULL_RATE=1` on the server
(every step moves the actors) should take the jerks away there.

### 26.109 Batch 6: the banker's talk and the walking actor, built and checked live (2026-12-12)

`online/batch-6` is `online/batch-5` (92d30dc08) with `online/banker-talk-0` (§26.107)
and `online/npc-walk-0` (§26.108, numbered 26.107 on its branch) merged. Protocol 193 and
schema 14 are as in batch 5. Clippy on `nvf-play` and `nvforever` is clean; one
`--release` build (3e47e71b7); the engine's tests were not run (the owner's standing
choice). The live check ran a copy of the owner's `server.toml` (another port, a home of
its own, `server-quests = 'own'`, `bank.esp`, `SpawnPoints.esp`) with real clients driven
over the agent bridge. All below is [observed] on that run unless it says otherwise.

- **The banker** (§26.107): a new player standing by the Novac bank's cashier
  (`bankcashier`, the bank's reference 0x904) is offered Talk; E opens the server's screen
  ("the server opens 0F000904's screen", "Tester2 opens the bank at 0F000904 (balance 0)"):
  the greeting, the balance, Deposit, Statement, Vault.
- **The walking actor** (§26.108): Goodsprings settler 00104F03 traced on a client
  (`NVF_ONLINE_NPC_TRACE`), 10 netbots beside the player. Through the middle of every walk
  (3 to 10 s each) every frame is drawn moving, 9 to 11 units a tenth of a second, with no
  stand and no jump; the one "placed, not walked" line is the actor's first place at the
  join. **What is left**: in the last 0.5 to 0.7 s of nearly every walk the states heard
  go moving, not moving, moving (0.1 to 0.4 s each) while the place still goes on at the
  walk's speed, so the walk clip breaks once or twice just before the actor stops. It is
  the same with `NVF_SERVER_FAR_SECONDS=0` and `NVF_SERVER_NPC_MOVES=0`, and the same with
  `NVF_SERVER_NPC_FULL_RATE=1` (every step moves the actors): so it is not the every-other-
  step move of §26.96 and not this section's fix; where the flag is lost at a walk's end is
  not found yet [hypothesis: the actor's arrival at its target]. Those two runs had the
  two real clients only (the `bots` line was lost to a mistake of the test kit).
- **Respawn points of a plugin** (§26.103, not checked live in batch 5): the owner's
  `SpawnPoints.esp` names four references `NVFRespawn*`; the server finds them ("6 spawn
  points (4 of plugins by NVFRespawn*, 2 listed)"). A player killed inside the Novac bank
  waits 120 s, is offered "Novac" and comes back there ("comes back at Novac
  (0x0008434B)"); one killed at the Goodsprings mailbox is offered the mailbox (a listed
  point, the nearest). The Editor IDs were first spelled `NVFRespawm*` and the server then
  found none of them ("0 of plugins by NVFRespawn*"); the copy in the game's `Data` folder
  still has that spelling, the one in the server's `mods` is the one read.
- **The rest at a glance**: accounts register and log in (`--register`, `--account`; the
  log-in form itself was not opened again); with 10 netbots and a client for 7 minutes
  the status line says 125 frames a second at the middle (19 at the least, as the bots
  came in), 1.6 GB, and no error or panic in the server's or the clients' logs.
- **Seen, not new**: `NewVegasAdditions.esm` of the owner's plugin list is not in `Data`
  or `mods` and is left out with a warning, on the owner's server too; a new account's
  start kit is given twice (50 caps for 25), as noted in §26.100's run.

### 26.110 The last stretch of a walk: drawn standing two frames in three (2026-12-12, online/npc-walk-1)

Batch 6's live check (§26.109): after §26.108 the middle of a walk is sent as moving
throughout, but in the last 0.5-0.7 s of almost every walk the states said moving / not
moving / moving while the actor went on at full speed, with `NVF_SERVER_NPC_FULL_RATE=1`
and with `NVF_SERVER_FAR_SECONDS=0` + `NVF_SERVER_NPC_MOVES=0` too [observed there, one
settler]. Found in the code [observed in the code; not run]:

- The last 64 units of a walk are the navmesh walker's, the character taken away
  (`residents::LAST_STRETCH`: packages send actors to chairs, beds and markers a character
  cannot stand in). 64 units at a walk is those 0.5-0.7 s.
- An online server updates a calm actor one frame in three, for the time owed
  (`SERVER_CALM_FRAMES`, §25). A character hides that: physics moves it every frame by the
  velocity it was given. The walker does not: its feet stand for two frames and go three
  frames' walk on in the third, and the body was drawn at the walker's feet.
- So two frames in three the body had not moved: no speed, and a state sampled on one of
  them went without `npc_flag::MOVING` (the same road as §26.108).

Now a server's actor that walks without a character is drawn on its way to where its
walker put it, over the frames until the walker's next turn (`residents::glide`: the pace
is set when the walker moves, the body arrives as the next step comes; a step over 128
units is a placement, drawn at once). It applies to any walk on the navmesh near a player
(the last stretch, a stuck actor's retry on the surface), not to the actors without a
body, which §26.100's `Shown` already sends on their way. The drawn body is up to three
frames (0.1 s) behind its walker; nothing changes off a server or with
`NVF_SERVER_CALM_FRAMES=1`.

Checked: clippy; the test `a_walker_moved_one_frame_in_three_is_drawn_moving_every_frame`
passes built alone (the engine's test build not run). **For the batch's live check**: the
trace of §26.109 on a settler's walk to its end: every state moving until the stop. To
tell it apart on batch 6's build: `NVF_SERVER_CALM_FRAMES=1` on the server should take
the end-of-walk breaks away there.

### 26.111 Revive taken out: a dead player only waits and respawns (2026-12-12, online/no-revive-0)

Owner, 2026-12-12: "надо вырезать revive". On a server nobody was meant to be revived
since P7 (§11.1), but co-op's revive was still in the code, and part of it still worked.

- **What a player still met** [observed: the code as of batch 6, not a run]: aiming at a
  dead player's body gave the rollover "E) Revive <name> (Stimpak)" (`nvf_play`'s
  `online::social::target` did not ask whether a server is played on); E did nothing
  there, and the rollover took Activate from whatever lay under it. A client's
  `Msg::Revive` was still passed on by the server to the player it named, whose game
  then stood its dead character up (`Event::Revived`, `Game::resurrect`) while the
  server went on holding it dead: a client that sent it (netbot's `revive`, or a changed
  client) could bring anyone back past the 120 s wait and the spawn points.
- **Taken out**: the message (`Msg::Revive`, kind 14, `Event::Revived`,
  `Session::send_revive`, the `revive_perk` bits; **protocol 193 → 194**, the golden
  packets written anew), netbot's `revive` command, the rollover and its action
  (`Action::Revive`, `ReviveKit`, the greyed "[No Stimpak]" prompt), the downed screen's
  co-op lines ("or wait for a revive", "Respawn by <name>", "<name> is reviving you":
  only the server's wait and spawn point are left), co-op's own 60 s respawn beside
  another player, the notes "<name> is down: go to them and revive them", and the
  revived player's get-up with the camera following the body (`player_knockdown.rs`).
- **Kept**: `online/client/revive.rs` under its name, now only the get-up of a player
  knocked down by a blast on the others' screens (`flag::LYING`); the death camera's
  slow lift of the black after a respawn; the Revive Unconscious Companions tweak
  (Stewie's, a single-player rule for companions, not a player's revive).
- **The two revive perks** (Healing Hands, Quack Surgeon, §"online perks") did nothing
  without a revive. Their records stay so that a character who took one still holds a
  perk the data knows, but they are not playable (nobody is offered them) and their
  descriptions say they are retired [design: mine; the owner may want them given a new
  use or the taken ones refunded].
- **Checked**: clippy only (nvf-net, nvf-play, nvforever, fnv-game) and nvf-net's own
  tests for the golden packets. **For the batch's live check**: a dead player's body
  shows no "Revive" rollover and the bag under it opens; the downed screen says
  "Respawn in N" over "at <point>", then "E) Respawn at <point>"; a player knocked down
  by an explosion still gets up on both screens; netbot's `fell` then `respawn` still
  works; old clients (protocol 193) are refused.

### 26.112 Another player is seen looking up and down (2026-12-12)

The owner: "нужно синхронизировать когда персонаж смотрит вверх и вниз". Read in the
code, not reproduced live:

- The view's pitch was already in every player's state (`net::PlayerState::pitch`, sent by
  `online::send` from `Player::pitch`, passed on by the server); nothing new goes over the
  network and the protocol stays 193.
- What was drawn from it: a puppet's flashlight, and its aim, but the aim only while its
  player held Aim (the block or sights key: `flag::AIMING`) or for 1.5 s after an attack.
  A player walking about with a weapon out and looking up or down was drawn standing
  level; so was one with the weapon away, whose puppet's head was switched off
  (`head_look::NoHeadLook`).

Now (`online::act`, client only):

- **Weapon out**: the puppet holds its aim for as long as its player's weapon is out
  (`fighting = drawn`), as that player's own body does in third person (`player_body`:
  the aim clip plays whenever the weapon is in hand). The aim's up and down forms
  (`attack_anims`) bend the body with the pitch, as they did before under Aim.
- **Always, weapon out or away**: the puppet's head looks at a point 4096 units ahead of
  its player's eyes along the heading and pitch (`online::look_point`, a
  `head_look::LookOverride` in place of `NoHeadLook`), so the head and neck tilt up and
  down within the neck's limits (`fnv_actor::head_look`: 30° up, 25° down [design]) and
  ease there as any head does. It still never turns to whoever stands near. A player
  down or lying (`flag::DOWN`, `flag::LYING`) has the head left to its animation, as
  before.

Not done: a player with the weapon away looking steeply up or down bends only the head
and neck (the original's third-person body does no more with the hands empty
[hypothesis, not checked against the original]).

Checked: clippy on `nvforever`, and the unit test
`online::tests::a_puppets_head_looks_along_its_players_view`. **For the batch's live
check**: two clients facing each other; one looks up and down with the weapon away (the
other sees the head tilt), then with a weapon out and without holding Aim (the body and
the weapon follow); drawing and putting away the weapon still plays its clips; a downed
player's body is not disturbed.

### 26.113 Batch 7: the end of a walk, no revive and the look up and down, built and checked live (2026-12-12)

`online/batch-7` is `online/p1-server` (150cbbaee, batch 6) with `online/npc-walk-1`
(§26.110), `online/no-revive-0` (§26.111, numbered 26.110 on its branch) and
`online/look-pitch-0` (§26.112, numbered 26.111 on its branch) merged; the code's
references follow the new numbers. **Protocol 194** (no revive; §26.112's "the protocol
stays 193" was written before this merge), schema 14 as before. The golden packets are
no-revive-0's, unchanged by the merge. `tools/smoke verify` is fine; clippy on `nvf-net`,
`nvf-play`, `nvforever` and `fnv-game` is clean; `nvf-net`'s tests pass (107); one
`--release` build (9edfb3f18); the engine's other tests were not run (the owner's standing
choice). The live check ran a copy of the owner's `server.toml` (another port, a home of
its own, `respawn-seconds = 120` where the owner's now says 1, the owner's plugins with
`SpawnPoints.esp`) and two real clients driven over the agent bridge. All below is
[observed] on that run unless it says otherwise.

- **The end of a walk** (§26.110): Goodsprings settler 00104F03 traced on a client
  (`NVF_ONLINE_NPC_TRACE`), about 2900 units from the two players, over two runs: 49
  walks (1.7 to 10.7 s). In all 49 every frame of the last 0.8 s is drawn moving; 48 are
  moving from the first frame to the stop. One, the first after the client joined, was
  drawn not moving for 0.42 s (one state heard without the flag) 1.5 s before its stop
  while the place went on, then moving to the end: not the last stretch's pattern of
  §26.109, seen once, cause not looked for. "placed, not walked": one line a run, the
  actor's first place at the join. Proven by the client's log, not looked at on screen.
- **No revive** (§26.111):
  - A player killed 115 units from another (`player.damageactorvalue` from the server's
    console): the crosshair on the body shows no prompt at all (screenshot), on the bag
    beside it "E) Open Duffle Bag", and E opens the bag.
  - The dead player's screen: "Respawn in 117" over "at Goodsprings mailbox", then
    "E) Respawn at Goodsprings mailbox", no other line (screenshots). E pressed with 117 s
    left does nothing; at the end it comes back at the mailbox, the nearest point (a
    listed one). With the listed points taken out of the copy ("4 spawn points (4 of
    plugins by NVFRespawn*, 0 listed)") the same death offers "GoodSprings" and the player
    comes back there after the wait (`NVFRespawnGoodSprings`, 1500 units from where it
    fell).
  - The server holds the wait against a client that does not: a netbot the server killed
    asked to come back 98 s later, "the wait is 120 s: not taken".
  - The message is gone: netbot's script refuses `revive` ("no such step"), and the wire
    has no kind 14 (`nvf-net`'s tests). A netbot of batch 6's build (protocol 193) is not
    let in: "packet(s) of another build dropped unanswered ... (protocol 193; this server
    speaks protocol 194)", 0 of 1 joined.
  - **Not checked**: a player knocked down by a blast getting up on both screens. A frag
    grenade at a player's own feet (70 health lost) and `player.pushactoraway` from the
    server's console knocked nobody down ("0 knockdowns"), so no knockdown was produced.
  - Netbot's `fell` then `respawn`: as before this batch, the server takes a bot's `fell`
    only as a hint ("the server's character lives: the server decides"), so the respawn
    after it is "not taken"; the bot's death and wait above were the server's.
  - Seen, wording only: the client's log still says "death camera: revived in online
    play" when a player respawns.
- **The look up and down** (§26.112), one client photographing the other from the side,
  about 180 units away (screenshots):
  - weapon away: the head and neck tilt up at +60° and down at -60°, the body stays;
  - a 9mm pistol out, Aim not held: at +50° the arm and the pistol point up and the body
    leans back, at -50° the body bends down with the weapon;
  - putting the pistol away and drawing it again play their clips (the hand goes to the
    hip and back, frames 0.2 s apart);
  - a downed player's view turned to +55° and -55°: its body on the ground is the same in
    all three shots.
- **The rest at a glance**: accounts register and log in again (`--register`,
  `--account`); no panic in the server's or the clients' logs; the clients' only errors
  are "Couldn't get swap chain texture: Timeout" while their windows were minimised. A
  server stopped with `stop` sends its players to the main menu ("The server has ended
  the game."), as it should; they were started again by hand.
- **Seen, not new**: `NewVegasAdditions.esm` of the owner's plugin list is still not on
  disk (left out with a warning). `/god on` sent by an admin's client did not keep a
  grenade's damage off it (not looked into).

### 26.114 A respawn is the server's own step: nothing to press (2026-12-12, online/auto-respawn-0)

The owner: "нужно что бы респавн сам был автоматический, без нажатия подтверждения".
Until now the downed screen counted the wait and then offered "E) Respawn at <point>";
the client's `Life::Respawn` was the ask and the server, which kept the wait, answered
it (§26.103, §26.111).

- **The server does it** (`online/life.rs`, `lives_server`): each frame, every player it
  holds dead whose wait (`respawn-seconds`, counted from the death the server saw) is
  over comes back: the same steps as the answered ask before (on the operations' path,
  the nearest spawn point told with the body, else where it fell; whole again; the
  starting kit; the audit line; Lua's `respawn` event; `Life::SpawnAt`). Server authority:
  no client message starts it, so a client can neither bring it forward nor hold it back
  [design: chosen over a client that sends the ask by itself; that would leave the
  moment to the client and to its clock].
- **One that cannot come back now** (its session not live, no spawn point and no place
  it fell) is tried again 10 s later (`RETRY_AFTER`), with a warning each time, not
  each frame.
- **`Life::Respawn` stays on the wire and does nothing** (a debug line): the protocol is
  194 as before, a client of batch 7 that still shows "E) Respawn" is brought back all
  the same, and its E changes nothing. Netbot's `respawn` step is left, to no effect.
  The 2 s the server allowed an early ask (`WAIT_SLACK`) is gone with the ask.
- **The client** no longer asks (`ask_respawn`, the Jump choice among points and the
  "Respawning" corner note are gone). The downed screen (`nvf_play`'s `online/downed.rs`)
  says "Respawn in N" over "at <point>" as before, then "Respawning" over "at <point>"
  with the picture at full strength, for the moment until the server's word arrives (the
  client counts from when it saw its death, a moment after the server did, so that is
  usually a frame or none). "You respawned" in the corner stays.
- **A wait of 0 s**: the body and the return can arrive in one frame; the client now asks
  whether its player is dead when the return is read, not before the frame's messages
  (it would have stayed dead where it came back) [hypothesis: read in the code, not
  run]. The owner's `server.toml` says `respawn-seconds = 1`.
- **Wording**: the client's log said "death camera: revived in online play" at a
  respawn (seen in batch 7, §26.113); it says "respawned in online play" now.
- **Checked**: clippy only (nvf-net, nvf-play, nvforever). **For the batch's live
  check**: a player the server kills comes back at the nearest point after the wait
  with nothing pressed (server log "comes back at ... (the server's own step, nothing
  asked)"), with `respawn-seconds = 1` and with 120; the screen shows "Respawn in N"
  then at most a moment of "Respawning"; a netbot the server kills comes back without
  its `respawn` step; a dead player who leaves and joins again (not looked into here:
  whether its wait starts anew).

### 26.115 No health bar over a dead player (2026-12-12, online/dead-hp-bar-0)

The owner: "надо убирать хп бар у мертвого игрока". Read in the code, not seen in a game
(clippy only: waits for a batch).

- **Cause**: another player's bar (§26.34) was drawn whenever this player had struck it in
  the last 20 s (`OverheadHealth.attacked`) and its health was known. Nothing asked
  whether it was alive, so the killer saw an empty bar over the body for the rest of the
  20 s, and a bar again over the same player if it respawned within them.
- **Now** (`nvf_play::world_marks` only, nothing new over the network, protocol 194 kept):
  `mate_bar` gives no bar while the player's state carries `flag::DOWN` (its own game says
  it is dead; `social::Mate::down`), and `overhead_health` forgets that this player struck
  it. After the respawn it has no bar until it is struck again, as any player not yet hit.
- **The name stays** over the body (my choice: whose body and bag it is; the owner asked
  only for the bar). To hide it too: add `!m.down` to the tags' filter in `draw`.
- NPCs were not touched: a dead NPC already had no bar (`is_dead` in `overhead_health`).
- **Batch live check**: kill a player (or a netbot told `down`) after striking it: the bar
  goes at once, the name stays; after its respawn no bar until the next hit.

### 26.116 Name tags and health bars keep to their heads (2026-12-12, online/hp-bar-drift-0)

The owner, 2026-12-12: the health bars and the names "sometimes slide off somewhere". No
picture and no case named; two causes were found by reading `nvf_play::world_marks`, none
was reproduced live (clippy only, the batch checks it).

- **Moved off the HUD's pieces** [observed in the code]. Every mark went through
  `safe_zone::SafeZone::clear`, which moves a mark's box the least way that leaves every
  piece of the HUD (each shown text, picture and box: the chat, the prompt and the target's
  meter at the crosshair, the corner's messages, the compass and the meters). That is right
  for a ping, which marks a place. A name tag or a bar says whose head it is over: moved, it
  stood beside the body or over another one, most often when the player looked straight at
  the other one (the prompt under the crosshair) or when the head passed behind the chat.
  Now only the pings are kept clear of the HUD; a tag or a bar stays over its head and may
  overlap a piece of the HUD.
- **A frame behind** [observed in the code]. `draw` runs in `Update` (`PlaySet::Ui`) and
  read the camera's and the bodies' `GlobalTransform`s, which are worked out in
  `PostUpdate`: the tag was placed with the frame before's view while the world was drawn
  with this frame's. Turning the view at 180° a second at 60 frames a second that is 3°,
  about 50 pixels of a 1080-line screen: the tags trailed their heads while the mouse moved
  and came back when it stopped. Now `world_marks::place` (`PostUpdate`, set `PlaceMarks`,
  after the transforms are propagated and before the interface is laid out) places each
  head mark's root again from this frame's camera and body; the mark carries whose head it
  is over (`OverHead`). nvforever's `mate_heads::track` (the other players' head bones)
  runs there too, just before it, so the head is this frame's as well.
- No protocol change, client only. Pings are placed as before (a frame behind; they are
  held at the screen's edge and moved off the HUD in `draw`).
- **Not changed, may still look off**: an NPC's bar stands `HEAD_HEIGHT` (144 units) over
  its feet whatever its body is (a gecko, a crouching or lying NPC); a player's tag follows
  its head bone, so it bobs with the head in a clip.
- **The batch's check**: two clients. (1) Look straight at the other player close by, with
  the prompt shown, and walk so that its head passes behind the chat and the compass: the
  name stays over the head. (2) Turn the view fast across a standing player and an NPC
  with a bar (hit it first): the tag and the bar stay on the heads, no trailing.
  (3) A ping (in a party) near a HUD piece still moves off it. (4) The game starts: `place`
  is ordered after `TransformSystems::Propagate` and before `UiSystems::Layout`; a
  schedule that cannot be ordered would stop the client at its start.

### 26.117 What a player wrote in the chat stands over its head (2026-12-12, online/chat-bubble-0)

The owner, 2026-12-12: "when a player wrote something in the chat, it should be over its
head". On top of online/hp-bar-drift-0 (§26.116), which changes the same drawing.

- **What is drawn** (`nvf_play::world_marks`, the name tags' own drawing): a player's
  newest chat line over its name tag, on a dark plate, wrapped at 330 interface units, at
  most 5 lines (more is cut, with dots; a word over 24 characters is broken). Nearby's
  line is white and Everyone's amber, as in the chat box. It stays 4 to 10 seconds by its
  length (3 s and 0.08 s a character) and fades in its last second; a newer line takes
  its place. The line is still in the chat box as before.
- **Which lines** [design]: a player's on Nearby and on Everyone. Not the server's own
  words (`say`, they have no player), not a command (`/party`, `/pay`...: the server
  sends those to nobody) and not a notice.
- **Who sees it** [design]: whoever sees that player's name tag, by the same rules
  (§26.34, §26.38): in sight (not through walls), within the name tags' range
  (`nametag-range`), not sneaking, not cloaked by a Stealth Boy, and the setting Player
  name tags on. A line on Everyone from a player out of sight is only in the chat box.
- **This player's own**: over its own body while its view is third person (no name, only
  the bubble, kept over its head and off the safe zone as the tags are, §26.116), when the
  server has sent the line back, so a line the server dropped (too
  soon after the last, a script's filter) has none. A chat line carries its sayer's name
  and no player number, so the client knows its own by time: the first player's line on
  the channel it wrote to within 3 s of sending (`ChatBox::take_said`, `own`).
- **No protocol change**: everything is the client's drawing over the lines it already
  hears; the server is untouched but for `chat_client` taking the said lines through
  `take_said`.
- Log: `world marks: chat bubble over <name>: <text>` (`this player` for its own).
- **Checked**: clippy (`nvf-play`, `nvforever`), with the unit tests of the timing, the
  word break and the echo compiled, not run. **Not checked live**: waits for a batch
  (two clients, `NVF_PLAY_TEST_CHAT="5:near:hello;12:all:a long line ..."` on one, the
  other looking at it; then behind a wall, sneaking, and the sayer's own in third person).

### 26.118 Batch 8: the respawn by itself, the dead player's bar, the marks on their heads and the chat over a head, built and checked live (2026-12-12)

`online/batch-8` is `online/p1-server` (578bf2b00, batch 7) with `online/auto-respawn-0`
(§26.114), `online/dead-hp-bar-0` (§26.115, numbered 26.114 on its branch),
`online/hp-bar-drift-0` (§26.116, 26.115 on its branch) and `online/chat-bubble-0`
(§26.117, 26.116 on its branch) merged; the code's references follow the new numbers.
The only conflicts were this file's notes. **Protocol 194**, schema 14, as before: none of
the four changes the wire (`Life::Respawn` stays and does nothing). Clippy on `nvf-net`,
`nvf-play` and `nvforever` is clean; one `--release` build (390893df6); no tests run (the
owner's standing choice). The live check ran a copy of the owner's `server.toml` (another
port, a home of its own, `respawn-seconds = 120` where the owner's says 1, no listed spawn
points, so the plugins' `NVFRespawn*` ones) and two real clients driven over the agent
bridge. All below is [observed] on that run unless it says otherwise.

- **The respawn by itself** (§26.114): a player killed from the server's console
  (`player.damageactorvalue`) at 20:35:24.41 ("it comes back in 120 s at GoodSprings");
  its screen says "Respawn in 118" over "at GoodSprings", later "Respawn in 7", "Respawn
  in 3", then the loading screen and the game at the point (screenshots), no key pressed
  on that client at any time. The server: "Tester2 comes back at GoodSprings (0x000DAEBB)
  with 5 stacks, 120 s after it died (the server's own step, nothing asked)" at
  20:37:24.41, 120.000 s after the death; the client: "You respawned".
  - **Seen, not looked into**: in the frame of the return the client's log says "online:
    you died ... in 120 seconds you respawn" a second time and "online downed screen:
    Respawn in 120" once, then "death camera: respawned in online play". Nothing of it was
    on the screenshots (taken seconds apart), the player stood whole (health 200, not
    down) and the server saw one death.
  - **Not checked**: `respawn-seconds = 1` and 0; a netbot (the copied database held its
    name with another password: "wrong name or password"); a dead player who leaves and
    joins again.
- **No bar over a dead player** (§26.115): one player shot another (11.5 dealt): the name
  and the bar over its head; killed 1 s later: 2 s and 11 s after the death (inside the
  bar's 20 s) the name stands over the body and no bar (screenshots). **Not checked**: no
  bar again after a respawn inside those 20 s (the wait was 120 s).
- **The marks on their heads** (§26.116): the game starts (the new `PostUpdate` order is
  accepted). Looking straight at a player 115 units away, "E) Interact / Tester2" shown,
  first and third person: the name is over the head. The view turned so that the head is
  beside the health meter and the compass (four views): the name is over the head, none
  moved aside. Eight first-person shots, each taken in the bridge call right after a jump
  of the view of up to 70° across the standing player, name and bar shown: both over the
  head in all eight; eight more in third person, the same. A shot is not tied to the
  frame of the turn, so this shows no trailing was caught, not the one frame itself.
  **Not checked**: an NPC's bar, a ping beside a piece of the HUD.
- **The chat over a head** (§26.117), the bridge's `say` on one client, the other looking
  at it from 300 units: Nearby's "hello" white on a dark plate over the name; Everyone's
  line of 105 characters amber, wrapped in five lines; each in the chat box too
  (screenshots; log "world marks: chat bubble over Tester2: hello"). The sayer's own, in
  third person: the plate over its own head, no name. Sneaking: no name and no bubble on
  the other's screen. Behind a house, 1075 units away (inside `nametag-range`): no name,
  no bubble, the line in the chat box.
  - **Cyrillic is drawn as question marks**, in the bubble and in the chat box alike
    ("Привет, как дела?" is whole in both clients' logs): the interface's font has no such
    letters here; not from this batch (the chat box does the same).
  - The log line "chat bubble over <name>" is written when the line is heard, also when
    nothing is drawn (the sneaking one's was logged, none on screen).
  - `NVF_PLAY_TEST_CHAT` did nothing: test aids are behind the `online-test-aids`
    feature, which a `--release` build for players leaves out; `say` took its place.
- **The rest at a glance**: accounts log in; no panic in the server's or the clients'
  logs. **Seen, not new**: `NewVegasAdditions.esm` is still not on disk (left out with a
  warning); a client left alone goes to third person, and the bridge's
  `control {third_person: false}` did not bring it back (the key F did).

### 26.119 A house's panel at its door: price, owner, bought there (2026-12-13)

The owner, 2026-12-13: dealing with a house is to be pleasant, not a line of words at the
top of the screen; aiming at it shows its price and what there is to know as a part of the
screen, it is bought right there, and a house with an owner shows only its owner's name.
Branch `online/house-panel-0` (from `online/p1-server` 74408bd0f; protocol 195, schema
14 as before). [design] throughout; clippy and the unit tests only, no build and no live
check (batch testing): what a batch must look at is listed at the end.

**What the server tells** (`server::housing::card_of`, `repl::House::Card`, a
`repl::HouseCard`): each house as each player reads it: its number, its doors outside,
its name, price, upkeep and the days a period lasts, its owner's name (empty: for sale),
what the reader is to it (nobody, its owner, one the owner lets in: a guest of its list or
a member of its party) and, for the owner, the days of upkeep paid ahead (negative: the
days before the house is lost). Sent to a player come into the world and whenever its
card changes (once a round, as the doors' list is). The notices a player got as it came
near a door ("for sale ...", "...'s house") are gone: the panel says it. Only the owner
behind with its upkeep is still told so in words, and `/house` answers as before.

**The panel** (`nvf_play::online::houses`) shows while the crosshair is on one of a
house's doors outside, within the reach of Activate: a framed box in the HUD's colour and
font over the place of the crosshair's prompt, the house's name as its head. For sale:
"For sale", "Price N caps", "Upkeep N caps / D days" (no row without upkeep) and
"E) Buy", E being the Activate control as bound. One's own: "Your house", the upkeep and
"Paid for N days", or "Not paid: lost in N days" with "Pay: /house pay". Another
player's: "Owner <name>" and nothing more ("You are a guest" under it for one it lets
in). The words are this game's own, in English: the HUD's font draws no Cyrillic yet.

**Bought there.** Activate on a house for sale asks once more ("E) Confirm: buy for N
caps", five seconds to press again, so that no house is bought by a slip of the finger),
then sends `repl::House::Buy` with the house's number. The server runs it as `/house buy`
of that house (the player must stand within 600 units of its door, as before; one
purchase a player a round), and its new card ("Your house") is the answer; a refusal
comes in words as `/house buy`'s does. With fewer caps than the price the line is greyed
("Not enough caps (you have N)") and Activate does nothing.

**The door's own prompt** ("Locked (Requires Key)") is not drawn and Activate does not
go to the door while the server does not let this player through it: the panel stands
for it (`houses::holds`, `houses::take_activate`, read by `reticle` and `activate` as
Quick Loot's are). A door the player passes (its own house, one it is a guest of while
the owner is there) keeps its prompt under the panel. An admin, whom every house's door
lets through, reads a house for sale with "Buy: /house buy" and opens the door with
Activate.

Verified: clippy -D warnings (nvforever, nvf-play, nvf-net); the unit tests of
`repl` (the card and the purchase there and back), of the panel (what it says for a house
for sale, one's own, another's; the two presses; the lines' order in the frame).

A batch must look at: the panel on a house for sale, on one's own and on another
player's (its place over the prompt, nothing cut, readable over a bright wall); Buy in
two presses, the caps taken and the panel turned to "Your house" within a second; too few
caps; the confirmation gone after five seconds and when the crosshair leaves the door;
no notice at the top on coming near a door; the door of one's own house still opened by
Activate; with a controller, the button's name in the line.

### 26.120 Small fixes taken from the parent repository (2026-12-13, online/upstream-fixes-0)

The owner, 2026-12-13: what can be taken from the parent repository
(LootJunkieAzza/NVForever), bug fixes, the picture and speed first; of the groups offered
the owner chose the small fixes. Branch `online/upstream-fixes-0` (from `online/p1-server`
52db5e304; no protocol or schema change). Each is the parent's own pull request, taken as
its diff against our tree (the parent at 7985c3124); clippy only, no build and no live
check (batch testing).

Taken whole, the diff applied as it is:

- #6501 serde_json 1.0.157 (RUSTSEC-2026-0649), both lock files.
- #4952 wgpu-hal: no descriptor pool of size zero (a crash at the start on Intel HD 630).
- #5056 lamp shadows: a point or spot view without its light's lists is skipped, not a panic.
- #4859 wgpu-hal: VK_TIMEOUT on acquiring the swapchain's image is tried again; a lost
  exclusive full screen is mapped.
- #5584 the pipeline cache is emptied when another build wrote it or a warm-up crashed
  (our test build changes often).
- #6617 DLSS keeps the frame on an out-of-VRAM warning.
- #7640 baked UI images stay within the GPU's texture limit (World Map zoom crash).
- #4842 fnv-sim: the equipped forms of an inventory are cached.
- #4833 the missing-texture cache is shared with the workers.
- #4758 residents: two per-frame sets keep their memory.

Taken by hand (a three-way merge, the conflicts settled for our tree):

- #7160 physics: a panic while a cell is prepared skips the cell instead of ending the
  run; on the server one bad cell no longer ends the server. The parallel `arrival` of
  #6876 that stood beside it in the parent is not taken.
- #5122 nav: a goal that cannot be reached is proved so by a backwards search instead of
  a search to the limit; #4886 a fighter with no way to its target waits before it
  searches again (`Agent::no_way_to`). Together these are the "cache failed path
  searches" idea of the paused performance work. Our `probe` timing in `find_path` is
  kept; the parent's slow-search log line is not taken.
- #5505, #4963 nav: incoming area doors indexed; walkable areas rebuilt only for spaces
  whose triangles changed.
- #4869 a CompileScript that failed is remembered until `force`.
- #4997 the GPU polling thread is stopped before the driver's teardown at exit.
- #4444 GPU memory over the budget is given back, shadows first, then multisampling.

Not taken: #6121 (the Pip-Boy's lost clicks: the code it mends, `sync_closed_pipboy`,
is not in our tree), #6314 (the main menu's MessageBoxEx deadlock: it stands on later
parent work, `BoxIdentity` and `save_repairs`; left for a larger port).

For the batch's live check: the server and a client start and exit cleanly (#4997:
no crash line at exit); NPCs still find their way and fight in Goodsprings, and one put
where it cannot reach the player stops searching every frame (the NVF-STATUS frame time
with such an NPC); a World Map zoom; scripts of the load order still compile.

### 26.121 The parent's picture fixes and a first part of its render speed-ups (2026-12-13, online/upstream-render-0)

The owner, 2026-12-13, chose the render and picture group of what the parent repository
offers (§26.120's list). Branch `online/upstream-render-0`, on top of
`online/upstream-fixes-0`; no protocol or schema change. Each is the parent's pull
request, merged three-way; clippy and the unit tests of nvf-assets, fnv-vfs and fnv-bsa
only. **No build and no live check: the shaders (.wesl) these change are compiled only
when the game draws, so the batch's client run is their first check.**

The picture, merged as they are: #4408 environment maps looked up at the vertex normal
(white streaks on the Goodsprings camper), #5350 cloud layers sorted by their bias (cloud
flicker), #5509 and #5538 TAA's history sized from what the pass writes, #7196 opaque
window shapes' environment map scaled by the scene light, #7521 FSR: particles mark the
reactive mask (fires no longer smear).

The picture, by hand: #3869 the parts inside a head cast no shadow; #5427 heads drawn
from both sides in the shadow maps (only `shadow_both_sides`; the parent's skin, foliage,
eye and hair key bits beside it are its Physical lighting and are not taken); #7168 every
NIF shape from both sides in the sun's maps; #5418 a placed model's particle systems
sorted by their emitter (dust flicker); #5891 coplanar shapes of one model drawn in
order (no flicker); #5658, #6962, #7157 blood on the world in its record's colour, kept
off bodies lying in it, the insects' no lighter than the human (the parent's decal-limit
row and its decals behind water, which stood in the same hunks, are not taken); #6389
severed-limb caps drawn as meat (a normal map's all-white alpha is no mask).

Speed, as they are: #4904 the parent's patches to bevy_pbr, bevy_shader, bevy_transform
(now vendored) and bevy_render, #5926 samplers shared by descriptor, #5927 one mesh bind
group layout on storage-buffer devices, #5940 Vulkan staging memory, #5239 DDS sizes
read from a bounded prefix of the file.

Changed to fit our tree: #7521's MetalFX early return is out (no MetalFX here); #5538's
test of a rejected extent is out (it needs the parent's vendored bevy_core_pipeline);
#6389's test checks the block upload only (our tree has no CPU decode for a GPU without
BC textures); our decal tests are kept as they were.

Not taken, each standing on parent work after our base: #6032 and #7246 (actor glow
masks, blended_discard), #6616 with #5240 (the shadow pools' shrink, whose fault #6616
mends), #5194 (GTAO), #4529 and #4906 (solid_cores; #4906 also rewrites `main`'s plugin
set where our headless server is), #4913, #4782, #4910, #6311, #5635, #6900, #7476,
#7490, #7501 (many hunks in nif_mirror, the shadows, the texture cache), #5298, #5392,
#5969, #5970, #5966 (SSGI and other passes we do not have).

For the batch's live check, on a client: a start to the world with no shader error in
the log; faces and heads in sunlight and under a lamp (no holes in their shadows); blood
on a wall after a shot (red, not soot) and none drawn over the body; a fire under FSR;
TAA on and a window resize; the Goodsprings camper; a dismembered limb's cap; frame time
against the last build in Goodsprings.

### 26.122 Batch 9: the parent's small fixes and its picture fixes, built and checked live (2026-12-13)

`online/batch-9` is `online/upstream-render-0` (836144f49: §26.121 on top of §26.120 on
top of `online/p1-server` 52db5e304) as it is: nothing merged, nothing changed in the
code, the build needed no fix. **Protocol 195**, schema 14, as before. One `release-quick`
build (26 min, a new worktree) for the live check, one `--release` build (20 min,
836144f49) for the players' build and the frame times; clippy was the branches' own; no
tests run (the owner's standing choice). The live check ran a copy of the owner's
`server.toml` (another port, a home of its own, without `Titans of The New West.esp`) and
two real clients driven over the agent bridge, 1280x720 windows. The owner's own server
and four games ran on the machine the whole time (CPU at 80-100 %), which bounds what the
frame times below can show. All below is [observed] on that run unless it says otherwise.
Screenshots: `Desktop\NVForever-batch-9-shots` (their names in brackets).

**§26.120, the small fixes**

- **Start and exit**: passed. The server and both clients start; a client closed by its
  window (five times) and the server ended by `stop` (twice) each end with "run log: the
  game exited normally", no crash line, no process left (#4997). A client's first start
  says "pipeline cache: cleared (3 files), written by an earlier build" and builds it anew
  (#5584).
- **NPCs find their way and fight**: passed. Three coyotes spawned beside a player in
  godmode attack at once ("npc combat: ... swings at ... from 73 units", hits of 16.4
  doubled by `npc-damage`), follow it 750 units over a slope and attack again (a1); feral
  ghouls the same. The server's `work_ms` stays 7.9-8.0 ms a frame through it (quick
  build, 144 Hz, two players), the slowest frame 10.8 ms.
- **An NPC that cannot reach the player**: not checked. No place a player can stand where
  a fighter has no way was found with what the bridge and the console offer (no teleport
  online: the server's `player.setpos` does not move a client; `walk_to` only goes where
  the navmesh does), and the wait of #4886 writes no log line to tell it by. Worth a log
  line, or a netbot parked off the navmesh, for the next batch.
- **World Map zoom**: passed. The Pip-Boy's World Map opened (a key bound to it), the
  wheel turned 20 notches in: "magnification 1.25 ... 4.00", the map drawn at each step,
  no error (a3). Zooming out again was not sent.
- **Scripts of the load order**: passed. The same as batch 8's run line for line: "80637
  units decoded", "source compile: 5 of 80637 units picked", "5 units run from their
  source text, 0 kept their bytes".

**§26.121, the picture fixes** (the shaders' first compile)

- **Shaders**: passed. No shader, pipeline or validation error in any client log (default
  settings, FSR 3.1 Quality, TAA, lamp shadows on Quality); the first start: "219
  pipelines asked ... 0 failed, 0 left to build", "composed shaders: saved 161".
- **Faces and heads**: passed. A player's face in the 11 o'clock sun from 59 units: the
  shaded side whole, no lit holes (b1-face-in-sunlight, its crop). In the Prospector
  Saloon with lamp shadows on Quality ("24 cast"): a player's head against a bulb and a
  settler at the bar, each a whole dark shape, the stools' shadows on the floor
  (b1-head-under-lamp). Actors in the saloon are drawn very dark; the build before
  (52db5e304) draws the same settler as dark from the same spot (b1-saloon-old-left).
- **Blood**: passed in part. A 9mm kill of a coyote leaves a red splatter on the ground
  behind it ("BloodSpoutRedData splatters blood (DecalBloodSplatter01) on the world
  behind a shot actor"), red after 5 s too, and the red wound on the hide (b2). **Not
  caught**: blood on a wall (the one coyote shot in front of a brick wall left none that
  the shots show), and a body lying in its own blood (the bodies fell beside the
  splatters). **Seen once, not again in nine more kills**: a soft black patch on the
  ground about two coyotes wide beside the bodies, in a shot taken in the frame of a
  kill; no later shot of the place has it.
- **A fire under FSR**: passed. A Flamer's flame over a bush under FSR 3.1 Quality
  (853x480 to 1280x720): the flame whole, no smear behind it in two shots a second apart
  (b3). A campfire was not looked at (none listed near).
- **TAA and a resize**: passed. TAA on ("taa: on for a view: its history starts over"),
  the window set to 1000x620, 1700x950 and back to 1296x759: the picture whole at each
  size, no error, no black frame (b5).
- **The Goodsprings camper**: passed from 500 units and nearer (b6): no white streaks on
  its skin, also under FSR (b3 has it behind the flame). No shot from beside it.
- **A severed limb's cap**: not checked. Online nothing is dismembered: fourteen kills
  with a Riot Shotgun and Bloody Mess write no "dismember:" line on the server or a
  client (§26's replication list has dismemberment as work to come).
- **Frame time**: no difference that this machine can show. `--release` against the test
  build before (52db5e304), the same account at the same spot and view in Goodsprings at
  11:00, default settings, 50 s each, old-new-old-new: the old build's frame split reads
  main 9.0-13.2 ms, render 6.5-8.7, GPU 2.7-5.7; the new one main 10.3-12.8, render
  6.5-9.1, GPU 2.4-5.0 (one reading 8.6). With the display's cap off both ran 70-87
  frames a second. The spread inside a run is larger than any gap between the builds.

**The players' build**: `Desktop\NVForever-online-test` has the new `nvforever.exe` and
`netbot.exe` (`--release`, build-id 836144f49); the ones before are
`NVForever-online-test-backups\nvforever.exe.old-52db5e304` and
`netbot.exe.old-52db5e304`. Nothing else there was touched (`server.toml`, the `home-*`
folders, `ads_sway.ini`). `NVForever-online-test-836144f49.zip` beside it: 72 files, no
`home-*`, no `ads_sway.ini`.

**Seen, not new**: `NewVegasAdditions.esm` is not on disk (left out with a warning); the
server's start writes "ERROR bevy_extract ... Sub app did not exist ... ClearColor" (the
headless server has no render app; batch 8's log has the line too); a client's window
left alone is minimised by something on this desktop and the bridge's screenshot is then
1x1 (restore it first); the bridge's `control {third_person: false}` does not leave the
third-person view; the server's `spawn <form> 2` names one reference twice in its
answer. `online/house-panel-0` (§26.119) still owes its live check: it was not part of
this batch.

### 26.123 The players' own factions: founded for caps, run in a window, named over the heads (2026-12-13, online/factions-0)

The owner, 2026-12-13: factions are needed, with a window to run one; a faction is founded
only for N caps; the window shows the faction's figures and runs it; the faction's name
stands over its players. Guilds of players, then: nothing of the data files' own factions
(FACT records, a player's standing with them) is touched. Branch `online/factions-0` (from
`online/p1-server` 52db5e304; protocol 196, schema 15). [design] throughout; clippy and
the unit tests only, no build and no live check (batch testing): what a batch must look at
is listed at the end. This is the first stage; what is left for later is listed too.

**A faction** (`server::factions`, its rules in `Book`, apart from the frame) has a name, a
leader, officers and members. A character is of one faction at most. Founding one takes
`price` caps from the founder as one operation (`ops`, kind `faction-found`); joining costs
nothing. Its name is 3 to 24 characters of Latin letters, digits, spaces, `-`, `'` and
`.`, one faction's whatever its case: the interface's font draws no Cyrillic yet, and a
name over a head must be read by everyone. The ranks:

- **Leader**: everything an officer does; makes a member an officer and back; removes
  officers; hands the faction over to another of it (and is an officer of it then);
  disbands it (the caps are not given back). The leader does not leave: it hands the
  faction over first, or disbands it.
- **Officer**: invites players; removes members.
- **Member**: leaves.

An invitation goes to a player of no faction who is in the world, waits five minutes for
its answer and is void when the faction is full or gone.

**Kept** in the database (`nvf_store`, schema 15): `faction` (number, name, when founded,
its members' kills and deaths), `faction_member` (the character's public id, its faction,
rank, since when, and its name as last seen, so a member away is listed by name) and
`faction_log` (founded, joined, left, removed, a rank, a new leader, disbanded: who and
when). Read at the server's start, held in memory, each change written at once; the kills
and deaths once a second when they changed.

**The window** is the server's own, drawn by the player's game as a script's is
(`repl::Window`, nvf-play `script_window`, §26.63): no new screen in the client, and the
server alone decides what a press does. F6 in the game (`repl::Faction::Open`) or the
chat's `/faction` opens it. Its ids start with `faction`, which a script's window may not
use (`scripting` refuses it); `factions_server` takes those presses before the scripts
take theirs.

- One of no faction reads what founding costs and what it carries, the factions there are
  (name, members, leader), types a name and presses Found; the server asks once more
  ("Found the faction X for N caps?") before the caps go. With an invitation it also has
  Join and Decline.
- One of a faction reads its figures: its leader, its members of how many at most and how
  many are in the world now, when it was founded, the NPCs and creatures its members
  killed and how often they died while of it, and its own rank; then its members as a list
  (name, rank, "here" for one in the world), the leader first. The buttons are its rank's:
  Invite (a list of the players of no faction in the world, to pick one), Promote, Demote,
  Remove, Hand over, Disband, Leave, Close. Remove, Hand over, Leave and Disband ask once
  more. After a press the window is shown again with what happened at its top.

The chat also takes `/faction accept`, `/faction decline` and `/faction invite <player>`.
Those a change concerns are told in a notice (invited, removed, a new rank; the members in
the world: one joined, left, a new leader, disbanded). The operator has `factions`,
`faction info <name>` and `faction disband <name>`.

**Over the heads.** Once a second the server tells each player the faction of every player
in the world that it was not told yet (`repl::Faction::Tag`: the player's public id and the
name, empty for none; one gone from the world is taken back). The player's game
(`nvf_play::online::factions`) keeps them, and `world_marks` writes `<Name>` as a line over
that player's name, under what it wrote in the chat, in the name's colour and with its
fade: seen where the name tag is seen (in sight, in range, not sneaking or cloaked). A
player does not see its own.

**Settings**: server.toml's `[faction]`: `enabled` (on), `price` (5000 caps),
`max-members` (30, at most 64: the window's list).

Chosen here, for the owner to confirm: the three ranks and what each may do; no refund on
disbanding; an invitation needs the player in the world; five minutes to answer; the name's
rules; the tag as `<Name>` over the name; F6; the default price and size.

Not done yet: a treasury (caps of the faction), a faction's own chat channel, no harm
between its members, a faction's house or base, kills of other players in the figures (the
server does not yet know who killed a player), ranks with names of the faction's own, the
figures in the server's window, Lua's events. The words are English only.

Verified: clippy -D warnings (nvforever, nvf-play, nvf-net, nvf-store); the unit tests of
`repl` (the faction's messages there and back), of `nvf_store` (a faction kept with its
members and its log), of the rules (founding, invitations, ranks, removing, handing over,
disbanding, what is read back, the windows' buttons for each rank) and of the settings.

A batch must look at: F6 and `/faction` open the window; founding with too few caps, with
a taken name, with a Cyrillic name; founding with enough (the caps gone once, the window
turned to the faction's); an invitation taken by a second player (notice, Join in its
window, the member's line, "here"); Promote, Demote, Remove, Hand over, Leave, Disband and
their questions; the name over the other player's head (above its name, under a chat
bubble, gone when it is removed), nothing over one of no faction; the server restarted:
the faction, its members and their ranks are back; a script's window (the daily reward)
still works; `factions` and `faction disband` in the server's console.

### 26.124 Batch 10: the players' factions, built and checked live (2026-12-13)

`online/batch-10` is `online/p1-server` 3c0af435f (batch 9, §26.122) with
`online/factions-0` a19bdfc45 merged (§26.123, numbered 26.122 on its branch: batch 9 took
that number first). **Protocol 196**, schema 15. No other `online/*` branch was waiting.
Clippy -D warnings (nvforever, nvf-play, nvf-net, nvf-store), `--release` builds only (18
min; two more for the fixes below), no tests run (the owner's standing choice). The live
check ran a copy of the owner's `server.toml` (another port, a home of its own carried
over from batch 9, so the database went from schema 14 to 15 on it; no `[faction]` section,
so the defaults) and two real clients, 1280x720, driven over the agent bridge; the
window's keys were posted to the game's window as key messages, since the bridge's `key`
gives no keyboard event and the window reads those. All below is [observed] on that run.

**Passed**: F6 and the chat's `/faction` open the window; founding with 250 caps is
refused with what it costs and what is carried; a name of two letters is refused; a name
taken is refused whatever its case; founding with enough asks once more, takes the 5000
caps once (6250 to 1250) and turns the window to the faction's; the list of the server's
factions for one of none; an invitation from the window's list and from `/faction invite`
(the notice, Join and Decline in the invited one's window, `/faction accept` and
`/faction decline`); the member's line with its rank and "here"; Promote and Demote (the
notice "you are Officer now"); Hand over with its question (the old leader an officer
then); Remove with its question (the notice to the one removed); Leave with its question;
Disband with its question; `<name>` over the other player's name, under its chat bubble,
gone when it is removed or the faction ends; the server stopped and started: "1 kept, 2
members", ranks as they were, the tag back over the head; the operator's `factions`,
`faction info <name>` and `faction disband <name>` (the members told). The buttons are
each rank's: a member has Leave and Close, an officer Invite, Remove, Leave, Close, the
leader all seven.

**Fixed in the batch** (nvf-play `script_window`, so every server window, a script's too):

- The leader's seven buttons shared one row and were drawn over each other; four with a
  long label too. The buttons stand in rows now, as many in a row as the longest label
  leaves room for, three at most; with no list, Up and Down go a row up and down.
- A line of the text ran out of the frame: the wrap was at 90 characters, the frame holds
  about 57 of the small face. It wraps at 56; the hint line under the buttons is shorter.
- Escape closed the window and opened the pause menu on the same press. The pause menu
  leaves that press to the window now (`ScriptWindows::closed_now`, as the social wheel's).
- "(1 members)" in the invitation's line.

**Not checked**: a Cyrillic name (posted key messages type none; the rule has its unit
test); the kills and deaths in the figures (nobody killed or died while of a faction); a
script's window after the change (the daily reward of both accounts was on its wait: its
chat line came, no window); a faction that is full; an invitation running out.

**Seen, left as it is**: one removed from a faction while its window is up keeps the old
window until it presses something; the leader is not told when its invitation is
declined; the invite list still names one already invited; a name typed is kept in the
case typed, and nothing typed here had a capital (the posted keys carry no Shift), so
capitals in a name over a head were not looked at. The console's `restart` ends the
server for whatever started it to start it again: run from a shell, as here, it stays
down (as before this batch).

### 26.125 The parent's whole client picture: Physical lighting, bounce light, clouds, HDR and their rows (2026-12-13, online/upstream-render-full-0)

The owner, 2026-12-13: the parent's graphics settings, PBR and the rest are the client's
own, so take them. Branch `online/upstream-render-full-0` from p1-server 9e914b25d (batch
10); no protocol or schema change. The parent is LootJunkieAzza/nvforever at 1f9b22404.
Unlike §26.121 this is not PR by PR: the parent's render files are taken whole, which
also brings the 21 PRs §26.121 could not take (#6032 #7246 #6616 #5240 #5194 #4529 #4906
#4913 #4782 #4910 #6311 #5635 #6900 #7476 #7490 #7501 #5298 #5392 #5969 #5970 #5966).
Clippy with `-D warnings` and `--all-targets` of the whole engine workspace and the root
workspace (nvf-launcher's `firewall` field warns on Linux only, as on p1-server), the unit
tests of nvf-settings-layout and fnv-vfs. **No build and no live check yet: the batch's
client run is the first time these shaders compile.**

How it was merged. Our root is a snapshot of the co-op folder, so for each of the 556
render files the parent changed since that snapshot, a three-way merge with the snapshot
as base: the parent's version plus what our own commits changed since. Taken: every crate
under engine/vendor (bevy_pbr, bevy_render, bevy_core_pipeline newly vendored,
bevy_post_process, bevy_light, bevy_shader, bevy_transform, naga, wgpu-hal, wgpu-ffx,
gpu-allocator, gilrs; not winit, Android only), nvf-assets, the new nvf-rtgi and
nvf-rtgi-live, crates/nvf-build, fnv-pbr, fnv-dds, the NIF/BSA/VFS readers, and in
nvforever the sky, image space, water, lights, particles, shadows, terrain, grass, trees,
reflections, TAA/FSR/DLSS/upscaler, memory budget, draw distance, graphics and settings
files, plus the new modules (physical_*, medium*, volumetric_clouds*, cloud_archetypes,
atmo_luts, rtgi_*, rt_shadows, ssgi, sss, surface_buffer, hdr, tone_presets, lut,
solid_cores, gpu_occlusion, quality_governor, deferred_present, scene_cube, place_layers
and others).

Kept ours where the online game needs it: the anti-cheat lock of fnv-vfs (§26.24, now
also on the parent's loose-layer walk; `Vfs::add_loose_dir` again for the exe's own
assets), the headless server's texture stand-in (`nvf_assets::texture::HEADLESS`),
fnv-world and fnv-install (the parent's few new readers added by hand), actor.rs and
anim_blend/anim_play (SMP hair, `parts_over`, `part_rest`), the World/Streamer fields of
online play, `own_player` on decals and the weather, our draw_distance and window_mode.
The fork's fuller fire (embers, smoke, volumetric flame; off by default) is put back into
the parent's particles and Graphics (row `fuller-fire`).

`--server` stays headless: every new render plugin (HDR, atmosphere tables, cloud
archetypes, physical aerial, volumetric clouds, air medium and light, solid cores,
physical IBL, tone presets and LUTs, SSS, surface buffer, bounce light volume, GPU
occlusion, place layers) and the bounce light's systems, RT lamp shadows and deferred
present are added through `presentation::drawn`, so a server adds none of them.

Replaced by the parent's: the snapshot's texture side cap and GPU-out-of-memory recovery
(the parent bounds texture bytes, trims caches on travel when the GPU budget is tight,
wired into our `world::travel`, and has the Texture size row; on running out of GPU
memory it stops as the parent does); the snapshot's emissive hue and blend/z-buffer
tweaks in nif_spawn.

Not ported, with stand-ins (resources never inserted, so readers see none): seamless
doors (`nvf_play::seamless`, `world::StagedRoot`), the preset editor (needs egui tools),
code mods' weather and camera overlays (`codemod_weather`, `camera_overlay` keep only the
types and layers), Android and mobile performance (`mobile_performance`), the benchmark
(`benchmark`), split screen, co-op peer flashlights, `--preview-weather`. Bullet rings on
water are drawn by the parent's water but nothing makes them online yet
(`ShotVisuals::water_entries`, combat runs on the server). The Toggle Visual Preset key
is in the controls, unbound. The parent's settings layout came with rules for rows we do
not have (co-op, voice chat, the drawn crosshair's rows): those rules are left out.

Known gaps: the volumetric clouds do not hold the loading screen; `SaveShotSystems` is
empty (save thumbnails under HDR may look different); Physical lighting is greyed while
the mount has no material pack (the parent's rule).

For the batch's live check, on a client (E: data, `--data` given): a start to the world
with no shader or pipeline error in the log; the Graphics tab's new rows (Physical
lighting, Subsurface scattering, Reflections on authored materials, Bounce light, RT lamp
shadows, SSGI, Volumetric clouds, Volumetric light, HDR output, Tonemapping preset, Texture
size, Occlusion culling, Adaptive quality) each switched and the next start; Goodsprings
by day and night, an interior, a fire with Fuller fire on and off; a fast travel (the
travel trim line when the GPU is tight); frame time and VRAM against 9e914b25d. On the
server: `--server` starts headless (no GPU, the presentation line), 10 netbots, a client
joins and plays.

### 26.126 The parent's AI fixes for the server: `fnv-ai` taken whole (2026-12-13, online/upstream-ai-0)

The parent repository's package E (upstream-pick list, research 2026-12-13): its NPC AI
fixes since the base ae5028f5a, taken by bringing `crates/fnv-ai` over whole from the
parent's main e5c91fd40 and merging it three ways with this fork's own changes, then
carrying over only the parts of `fnv-game`, `fnv-sim`, `fnv-nav` and `engine/` those AI
files ask for. No protocol or schema change.

**In** (parent PR numbers): #7316 a fighter that cannot reach its target hides, moves on
when hit and attacks once reachable (out of reach, `OutOfReach`, `REACH_TRIES`); #7182
follow and escort gaps; #7197 actor teardown leaks (`lets_go_of_furniture`); #7749 a goal
no drop or door reaches is settled before the safe-drop retry (`no_drop_or_door_reaches`,
`DropDoorLinks` cache); #4175 an unreachable alert is given up (`abandon_unreachable_alert`,
`clear_stale_space_alarms`); #4899; #5708; #7178; #7526; #6365's AI part; #4849; #6992
dropped items pulled back from walls; #5422 actors that fall; #7175 a cornered actor's
flee loop (`Flight::cornered`, `cornered_anew`); #4196 package conditions; #5473 ambush
detection and forced combat (`spring_ambush`); #5472 Find packages re-greet; #7192;
#7327 navmesh obstacles of enable parents (`ever_cuts`); #7704 ITR SetNoWeaponSearch and
SetPreventWeaponSwitch (the gun's turn rule left out, `set_takes_turns` is not in the
parent either); #7699 a sandboxer's live Energy; #7708 Not Pushable actors; #7713 Minimal
Use doors left out while another way leads there (`through_minimal_use`, the failure
cache's fingerprint counts it); #7701 GetCurrentAIProcedure 9 for a spectator; #5679 the
sandbox GMST defaults; #7296 Dialogue packages never walk the player (the player lead and
`dialogue_lead_walks` are gone; the actor waits, `AwaitsTrigger`); #7715 an ambush is not
sprung on a friend or ally; #7712 super mutant creatures swap weapons by combat style; and
the fnv-sim side of #4912 (`presence_epoch`, `nav_presence_changes_since`, the
`touched_refs` / `sorted_refs` / dirty-cell bookkeeping that `fnv-ai` reads to skip work).

**Kept from this fork** where the two differ: the seat a player sends an actor to
(`seat_override`, `SEAT_LINGER`), the online server's calm frames and far-actor counters
in `Ai`, `is_any_player` for "a player" (never `PLAYER_REF` where any player is meant: the
parent's new `PLAYER_REF` uses in `fnv-ai`, `actor_values` and `awareness` were turned to
`is_any_player`), the nav probe timing, residents' log levels, and the spectators' rule for
a foe the world does not know of (where it last measured from).

**Answered here for the parent's co-op and code mods** (`fnv-game/src/ai_asks.rs`, the
fork has neither): `in_player_conversation` false, `barter_quote` unchanged, `time_held` =
`in_menu`, `talks_with_player`, `RefExtra::fallen`, `is_frenzied`. `energy_level` reads
SetAV's base (else the AI data) plus ModAV/ForceAV, without damage.

**Not in**: #7188 package lifecycle (hold for talk, restart of a finished package), #7392
the flee-package's script reads (10/16), #7076's game side, #7623 hearing events, #7199
script looks, #7601 re-rooting; their parent tests were dropped with them (errands: Find
passes over the player, the flee reads line; hour_jump: kept timed package; package_choice:
the three reentrancy tests; talk/carry: the co-op speaker tests; npc_combat and residents:
tests of parent-only functions).

**Checked** (cloud, no build of the game, no live run): `cargo clippy` of the root
workspace (nvf-launcher left out: its `firewall` warning is on p1-server too) and of
`engine/` with `-D warnings`; unit tests of fnv-ai, fnv-nav, fnv-sim and fnv-game: all
pass but `player_ref_guard`, which fails on p1-server 9e914b25d too (online/* counts);
its list gained `fnv-ai/src/social/sleeping_sandbox_tests.rs 3`. **The batch's live
check**: NPCs in Goodsprings walking, sitting, sandboxing and fighting a player and each
other; an NPC that cannot reach a player on a roof hides instead of standing; Minimal Use
doors; frame time of the server with netbots against p1-server.

### 26.127 The parent's server speed-ups for the simulation (2026-12-13, online/upstream-perf-0)

On top of online/upstream-ai-0 (§26.126; they share #4912). No protocol or schema change.
The number is the next free one on this branch; a batch renumbers.

In, ported one pull request at a time with `git apply --3way`, oldest first:

- #4912: refs touched since the last look are kept per world (`touched_refs`, `instance_id`,
  non-actor creations by generation), so per-frame passes in phys, perks, data, script and
  NVSE/JIP functions look only at what changed; phys keeps a fast hit-volume path.
- #4665: actor ability effects synced only for actors whose effects changed; the fork's
  `sync_loaded_actor_effects_tick` kept.
- #5924: placed refs looked up through a hot index (`placed_hot_tests`).
- #5411: actors bucketed by cell (`ActorCellBuckets`) for cell-wide questions.
- #5283, part: the residents' AI log lines are formatted only when that log level is on;
  the "holds fire" line moved to debug. Also its faction rule: when an actor has both an
  Ally (2) and a Friend (3) reaction toward another, Ally wins [observed by the parent:
  2026-11-25, FNV 1.4.0.525, w6d8_26_multifaction_precedence_and_disguise_override]; the
  fork's test said the opposite as a [hypothesis] and now follows the observation. Both
  still never attack each other.

Not in: #4751 (NVSE dispatch rewrite, heavy conflicts with the fork's functions), #7745
(zones, needs #7365/#2866 first), physics #4962 #4753 #5968 #5919 (the parent vendored a
patched rapier3d, ~100k lines; the fork has no vendor copy), #7175 (already in §26.126),
#5271/#5286 (measure first), the rest of #5283 (nif/crash/data parts collide with fork files).

Checked in the cloud: root clippy (workspace without nvf-launcher, whose `firewall`
warning is already on p1-server) and engine clippy clean; fnv-ai, fnv-nav, fnv-sim,
fnv-game, fnv-phys, fnv-script tests pass except `player_ref_guard` (red on p1-server too).

Batch live check: netbots before/after on p1-server vs this branch (NVF-STATUS frame time
with 10 and 30 bots in Goodsprings and the Strip), NPC fights and deaths, items dropped and
picked up, doors, stimpak use, a faction-ally pair not fighting; server log free of new
warnings.

### 26.128 A server's window in the menus' look, worked with the mouse (2026-12-13, online/window-style-0)

The owner, 2026-12-13, on batch 10's factions window: "the window is no good: it must be
pretty, and worked with the mouse". The window is the one every server window is drawn by
(nvf-play `script_window`: the factions', a Lua script's), so all of them change; what the
server sends (`repl::Window`) is as it was, **protocol 196** unchanged. [design] throughout.

- **Look**: a framed panel in the menus' amber over a dimmed game, in the middle of the
  screen; its title in the menus' large face over a rule, a cross in the corner. The words
  are wrapped by their real widths in the small face (not by a count of characters). A
  line `Word: value` has its word dim and the values of all such lines in one column; a
  line ending in `:` is a dim heading. The list is rows, the pick in the menus' highlight
  box; a row `a - b - c` has `a` at the left and the rest at the right; a bar at the right
  when the list is longer than the ten rows shown. The line typed stands in a field under
  its hint. The buttons are framed boxes of one width (the widest label's), up to four in
  a row, the rows centred. The hint line of the keys is gone.
- **Mouse**: the pointer is free while a window is up (`player::grab_cursor`, as for the
  log-in form) and the view does not turn; a click picks a row or presses a button, the
  cross closes (the server hears `close`), the wheel moves the pick; the piece under the
  pointer is lit. The dimmed game and the panel itself take the click and do nothing.
- **Keys** as before (Up and Down go a row of buttons when there is no list).
- The agent bridge has `click {x, y}`: a touch on the window at that point, which the
  menus take as they take the mouse, so a check clicks without moving the desktop's own
  pointer (key messages posted to the window carry no pointer: it leaves at once).

Verified: clippy -D warnings (nvforever, nvf-play); a `--release` build, a server and two
real clients [observed]: the windows of one of no faction (with and without an
invitation), the question before founding, the leader's with two members, the invite
list; by clicks: Invite, a row of the list, Promote, Join, the cross. Not looked at: the
light under a real mouse's pointer and the wheel (the clicks were touches), a list longer
than ten rows, a Lua script's window, other screen sizes than 1280x720.

### 26.129 A faction's treasury and its own chat channel (2026-12-13, online/factions-1)

The owner, 2026-12-13, picked the factions' second stage, and said of its third part: harm
between a faction's members stays on, always. So this stage is two things, and **there is
no setting that stops members hurting each other**: nothing in the hits' code asks about a
faction. Branch `online/factions-1` (from `online/window-style-0` ebe235a4e, §26.128, itself from `online/p1-server` 9e914b25d, batch 10;
**protocol 197**, **schema 16**). [design] throughout; clippy and the unit tests only, no
build and no live check (batch testing): what a batch must look at is at the end.

**The treasury** (`server::factions`: `Book::deposit`, `withdraw`, `put_back`): caps a
faction holds as one sum, 1,000,000,000 at most.

- **Any member puts caps in**, from what it carries: the caps are taken as one operation
  (`ops`, kind `faction-deposit`), then the treasury grows. Were the treasury gone between
  the two, the caps are given back (`faction-deposit-back`).
- **`[faction]`'s `treasury-withdraw`** says who takes caps out: `leader`, `officer` (the
  officers and the leader; the default) or `member` (anyone of it). The treasury shrinks
  first, then the caps are given as one operation (`faction-withdraw`, in the audit log
  too); were they not given, the treasury is as it was and nothing is written.
- **Kept**: the sum in `faction_treasury` (schema 16, a row a faction, gone with it); who
  and how much in `faction_log` (`deposit`, `withdraw`; detail `<caps> caps, <name>`).
  The server's start reads the sum and the last 20 ins and outs of each faction back.
- **The window**: the faction's page reads `Treasury: N caps` and has a Treasury button,
  for every rank (the leader has eight buttons now, the most a window holds). It opens a
  page of its own (window id `faction-treasury`): the sum, the caps the member carries,
  the last 20 ins and outs as its list (`today - Ann put in 500 caps`), a field for the
  amount, Put in, Take out (only for a rank that may; the others read who may) and Back.
  The page is the server's window as the others are, so the window of §26.128 draws it:
  its `Word: value` lines in a column, a row of the list split at its first ` - `.
- **The chat's** `/faction deposit <caps>` and `/faction withdraw <caps>` do the same.
- The members in the world are told of each (`<Faction>: Ann put 500 caps into the
  treasury`).
- **A faction disbanded** by its leader hands its treasury to that leader (the question
  says so). Disbanded by the operator, to its leader when that one is in the world;
  otherwise the caps are gone, and the console and the log say how many. `faction info`
  names the sum.

**The faction's chat**: the chat has a third channel, `repl::chat_channel::FACTION` (2).
The bytes of a chat line are as they were; the protocol's number rose because a game of
196 would take such a line for a Nearby one and write it over a head.

- **Writing**: Tab in the chat box goes Nearby, Everyone, Faction, the last only for one
  of a faction (the game knows its own faction from the tags the server tells, by its own
  public id: `Factions::mine`). `/f <words>` says them to the faction on any channel.
- **The server** (`chat_server`): the line passes the scripts' chat filter and their
  `chat` event as any other (its channel is named `faction` there), then goes to the
  factions (`Factions::said`), which send it to the sayer's faction's members in the
  world, wherever they are, the sayer too (`Frame::say`). One of no faction is told so.
  Log: `factions: [<Faction>] <name>: <text> (N heard it)`.
- **Reading**: `[Faction] Ann: text`, in blue (Nearby white, Everyone amber, the server
  green). A faction's line is never the one over a head (`ChatBox::said_by`, `own`): it is
  its members' alone.
- Test aids: netbot's script `fsay <text>`; `NVF_PLAY_TEST_CHAT`'s channel `faction`; the
  agent bridge's `say` with `channel: "faction"`.

**Defaults taken, the owner's to change**: the officers take caps out as the leader does
(no limit a day); nothing is charged on either way; members that leave or are removed
take nothing with them; an operator's disband with the leader away loses the caps.

**Not done**: a rank's own limit a day; the treasury paying for anything (a faction's
house, its upkeep); the whole log on a page (only the treasury's lines are shown); the
faction's chat read back after a rejoin (lines are not kept); Lua's events for either.

**A batch must check**: the database going from schema 15 to 16 on the owner's home (a
`.bak` beside it); Treasury on the faction's page for a member, an officer and the
leader, by clicks in the window of §26.128; Put in with more than is carried, with 0, with letters; Take out by a member
(no button; `/faction withdraw 5` refused), by an officer, more than the treasury holds;
the caps on the player really changing (the Pip-Boy) and surviving a rejoin; the server
restarted: the sum and the ins and outs are back; the leader's eight buttons fitting
their rows in the window as it is drawn now; disband with caps in the treasury (they come
to the leader); Tab reaching Faction only for a member, `/f hello` from Nearby; a second
member far away (another cell) reading it, one of no faction not; no bubble over the
sayer's head for a faction's line, one for a Nearby line still; `treasury-withdraw =
'leader'` in server.toml.

### 26.130 Building in one's own house, stage B0: the server's side and `/build` (2026-12-13, online/house-build-0)

The owner, 2026-12-12: building in one's own property (furniture, containers), and
2026-12-13: go, with no answer yet to the open choices, so the defaults below are this
session's [design] and are listed for the owner. Branch `online/house-build-0` (from
`online/p1-server` 9e914b25d; no protocol change, no schema change). Clippy and the unit
tests only, no build and no live check (batch testing): what a batch must look at is at
the end. Stages: B0 this, B1 a placing mode with a preview in the player's game, B2 a
catalogue window, B3 furniture that works and hiding a house's own clutter, B4 the batch.

**The catalogue** (`server::building`; server.toml's `building`, `--building <file>`, the
template `tools/online/building.toml`): one `[name]` table a thing, its `base` (an Editor
ID or a FormID; a static, furniture, a container, a light, an activator or a movable
static, nothing else), its `price` in caps and the `name` shown. `[building]` holds the
rules: `max-objects` 60 a house, `max-containers` 6 of them, `turn-step` 15 degrees,
`remove-refund` 50 percent. The template names 14 things of FalloutNV.esm (Editor IDs read
from the owner's plugin: empty containers, beds, a couch, chairs, tables, a rug) at prices
this session chose.

**Who and where**: only the house's owner (and an admin), standing in the house's cell
(`housing::home`: each owned house's cell, its owner, its doors inside). Houses are
interior cells, so nothing is built outside.

**A built thing** is a reference the world makes at run time (`World::place`), as a
bank's terminal is (§26.59): the players' games draw it and give it collision (nvf-play
`dropped`), `placed` (§26.46) keeps its row, so it stands after a restart or a fall. Which
references are built is a set in the server (`building::BUILT`) and the database's meta
`built`, written at each change and read before `placed` brings the world to its rows; a
number moved by that restore is renamed in it. A container built is emptied of what its
base holds (else a container bought and taken away again and again would be a source of
loot), and is one of the house's containers from then on: the house's rule of who takes
applies, and at a sale or an eviction its things go to the lost and found with the
others'; then everything built is taken away, nothing given back for it. A built
container whose move to the lost and found was refused stays until it is empty.

**Where it stands**: 120 units in front of the player, on the height of its feet, facing
the player, its heading brought to the turn step; not within 100 units of a door inside
the house (the way out stays free) nor within 50 of another player. No check against the
walls or other things yet: the player sees where it came to stand and moves it (B1's
preview is the answer to that).

**The chat's `/build`**: nothing or `list` (names and prices), `info` (how much is
built), `<name> [degrees]`, `remove` (the built thing nearest within 250 units: taken
away, half its price back; a container must be empty), `turn [degrees]`, `move` (the
nearest brought in front of the player). A turn or a move makes the thing anew under a
new number, so a container must be empty for those too. The price is taken as one
operation (`ops`) before the thing is made; the audit log names each build and removal.
Texts: `build.*` of the server's language files (English and Russian).

**Left for later**: the preview and free placing with a snap to the floor (B1); the
catalogue's window (B2); beds one sleeps in checked, lights, hiding the house's own
clutter (B3); the server's nav graph does not know the built things (NPCs do not come into
a house, so nothing walks into them); a co-owner or guest who builds.

**A batch must look at**: `/build bed` in an owned house (the thing seen by a second
player, walked into, there after a restart); a built footlocker starts empty, keeps what
is put in it through a restart, and a guest cannot take from it; `/build remove` gives
half back and refuses a full container; the limits; `/house sell` takes the built things
away and sends a built container's things to the lost and found; outside one's house
`/build bed` is refused.

### 26.131 Building in one's own house, stage B1: a placing mode with a preview (2026-12-13, online/house-build-0)

On top of §26.130, the same branch (protocol 198; no schema change). Clippy and the unit
tests only, never run: what a batch must look at is at the end. [design] throughout.

**The protocol** (198; `repl::House`, kind 17): `Catalog { first, total, step, items }`,
server to client, what there is to build (each thing's base object, price and name; 16
things an item, so a catalogue of any length comes in parts) and the turn step;
`Place { item, pos, yaw }` and `Remove { reference }`, client to server.

**The server** (`server::building`) tells each player's game the catalogue once a
session. A `Place` is `/build`'s own line `@place <number> <x> <y> <z> <heading>`, a
`Remove` is `remove <reference>`: the same checks and the same words as a line typed in
the chat (one's own house, the limits, the doors and other players, the price), and one
more: the place is within 600 units of the player's feet (`PLACE_REACH`). The heading is
brought to the turn step by the server whatever the game sent. `/build remove
<reference>` names the thing; without a number it is still the nearest.

**A player's game** (nvf-play `online::build`, nvforever `online::houses` moves the
messages): F8 opens and closes the mode while playing on a server with things to build.
Open, the thing chosen is drawn where the crosshair's line first meets the world within
450 units (the floor, a table's top: a free place, the height its own), facing the player
on the turn step: its model's shapes under the cell, no collision, no reference, seen by
this player only. Left and Right choose, Up and Down turn a step, Enter builds there,
Delete takes away the built thing the crosshair is on (a run-time reference; the server
says whether it is one of the house's). A panel at the top names the thing, its price and
the keys. The words are English (the HUD's font has no Cyrillic).

**Not done**: the preview is not tinted and does not say whether the place will be
refused (the server's words say so after Enter); no check against walls or other things
(the preview shows it); a thing's model stands on its own origin, so a model whose origin
is not at its foot stands in the floor or over it; F8 is fixed, not a binding of the
settings; arrows and Enter are read as typed keys and may also reach what else reads them.

**A batch must look at**: F8 in one's house shows the panel and the preview following the
crosshair, turning by 15 degrees; Enter builds where the preview stood and a second
player sees it; Delete on it takes it away; outside one's house Enter gets the server's
"only inside a house you own"; the preview goes when the mode closes or a door is taken;
no preview's collision (walk through it); a bed's and a footlocker's height on the floor.

### 26.132 A player's body stays in the world after its game goes (2026-12-13, online/offline-body-0)

The owner's pick from the FOnline ideas list (item 1; the idea only, no code or text of
FOnline's was read for it here). Before, closing the game was the way out of a fight: a
goodbye took the player out of the world that frame with everything it carried, a pulled
cable after the link's two minutes. No protocol change, no schema change.

- **The rule** [design] (`server::offline_body`): a player in the world (its session
  playing) whose character lives keeps its body, the stand-in, where it stood, for
  `offline-body-seconds` (180) from the moment its game was last heard, and not while its
  fight's timeout runs: `combat-timeout-seconds` (60) from the last frame an NPC in combat
  had it on its target or alarm list (`Awareness::hunted`) or it struck or was struck by
  another player (`hits::Hits::fought_lately`). Both in `server.toml` under `[upkeep]`
  (`--offline-body-seconds`, `--combat-timeout-seconds`); `offline-body-seconds = 0` is
  the old behaviour. A safe zone changes nothing: three minutes there too.
- **How** [design]: the session is not closed, it is *lost*, as a dropout always was. The
  link (`nvf_net::net::Session::set_bodies`) is told each body's slot, generation and
  quiet limit when that changes (`Duration::MAX` while a fight holds it). A goodbye from a
  listed player does not drop it: the peer is marked left, its address is put aside (kept
  for the log-in's same-address rule, `peer_addr`), nothing more is queued for it, no
  Hello with its token is taken for it, and the others are not told it left. The link
  drops it when its limit is over; one that left and is listed no more (it died) goes at
  once. A quiet listed player whose reliable lanes run over has its stream started again
  rather than being sent away (that would have taken the body out early).
- **Vulnerable and looted by the ordinary rules**: nothing new. The stand-in is hit as
  before (its health is the server's, §26.73); when it dies, `life` puts its bag down with
  what it carried, and a dead player's body is not held (its link's own two minutes).
- **Coming back** is the log-in as it was (`accounts`): from the address the game left
  from, the lost session is ended at once, the character is kept as the stand-in has it
  (hurt, if it was hurt meanwhile) and the new game stands where the body stood; from
  another address the log-in waits until the body is out.
- **Log**: `offline body: player N (session G) (<name>) is away: its body stays for 180
  s[, and until 60 s after its fight]`, `...'s body is out of its fight`, `...'s body is
  out of the world`.

Checked here: clippy -D warnings (nvf-net, nvforever); the link's unit test
(`a_goodbye_leaves_the_body_until_its_time`) and the rule's
(`a_body_stays_its_time_and_through_its_fight`). **For the batch's live check**: a client
closed out of a fight is still standing for the others and gone after three minutes with
`sessions: ... closed: lost for too long`; closed while an NPC fights it, it is killed, its
bag is there and can be looted; closed in a fight and logged in again from the same
machine, it stands where it was with the health the body had; two players, one shot by the
other and closed: held until a minute after the last hit; a client that only lost its link
and came back within the time plays on.

Not done [design]: the leaving player is not told its body stays (the pause menu's exit
could say so); the body stands as the player's last state drew it, not lying or asleep; a
body at a house's or an interior's door blocks nobody (stand-ins never did). `hunted` also
counts an NPC that has the player on its list while it fights someone else: the body is
then held until that fight ends.

### 26.133 The events' manager: statuses, needs between events, kept through a restart (2026-12-13, online/event-manager-0)

The owner's pick from the FOnline ideas list (item 6; the idea only, none of FOnline's
code or text was read for it here). Before, `server::events` (§26.32) ran each dungeon
door on its own schedule, from the server's start: nothing tied one event to another and
a restart started every schedule again. No protocol change, no schema change (one meta
row). The number of this section is this branch's: a batch gives it the next free one.

- **Status** [design]: every event is `never` (it has not run), `running` (open now),
  `passed` (it ran to its end and will run again) or `finished` (it ran its `times` and
  runs no more).
- **`needs`** in events.toml: a list of `<event>: <status>` (`ended` for passed or
  finished). An event with needs has no schedule of its own: each time all its needs come
  to hold it opens `first` minutes later (only if they still hold then), stays open for
  `open` minutes, and then waits until they stop holding and hold again; `every` is not
  read for it. Needs are asked of the statuses as the round found them, so the file's
  order does not matter. An event may not need itself or one the file does not have.
- **`times`**: how many times it runs (0: no limit); after the last, `finished`.
- **No `door`**: an event may have none. It says its words (those left empty are not
  said) and tells the scripts `event_open` / `event_close`; a script does the rest. So a
  chain "announcement, then the fight, then the prize" is three tables, the second with
  `needs = ['announce: passed']`, the third `needs = ['fight: passed']`.
- **Kept**: the meta row `events-state`, a line an event (its count, whether its needs
  held, its phase and the real time its phase ends), written when it changes. A server
  started again goes on from the same step, the time it was down counted: an opening that
  fell due meanwhile happens at the first round, an event found open is open again (its
  door unlocked, the dungeon not made anew) until its own time. An event new to the file
  starts as before. Not read before the database is (`Kept::store_opened`).
- **Seen**: `events` shows each event's status, its count ("run 2 times of 3"), its phase
  and whether its needs hold; `event open|close <name>` as before, now whatever its needs
  say; `event reset <name>`: as if it never ran. Lua: `nvf.events.status(name)`,
  `nvf.events.count(name)`; `list()` is unchanged.
- **Log**: `event: <name>: needs announce: passed; runs 3 times`, `... its needs hold
  (...): it opens in N min`, `... its needs hold no more (...): it waits`, `... shut; run
  N times, passed`, `... goes on as the database kept it: ...`.

Checked here: clippy -D warnings (nvf-lua, nvforever); the state's encoding and the
statuses in a scratch crate (the game's test binary does not link in the cloud container:
out of memory), the module's own tests written but not run. **For the batch's live
check**: an events.toml with `[first]` (no door, `first = 1`, `open = 1`, `times = 2`)
and `[second]` (`needs = ['first: ended']`, `first = 0`, `open = 1`): the chat says each
in turn, `events` shows never, running, passed; the server stopped while `first` is open
and started again: "goes on as the database kept it", it shuts at its old time and
`second` follows; after the second run `first` is `finished`; a script reading
`nvf.events.status('first')`; the owner's bunker event unchanged.

Not done [design]: conditions on anything but other events (a quest's stage, the players
online: a script opens the event then); a need of "not running"; the windows of an event
without a door for players (a script's).

### 26.134 Batch 11: built and checked live (2026-12-13/14)

`online/batch-11` is `online/p1-server` 9e914b25d (batch 10, §26.124) with eight branches
merged, in this order (the sections have new numbers): `online/upstream-render-full-0` 1fd360a97 (§26.125),
`online/upstream-perf-0` 8f83c8d71 (§26.127) with
`online/upstream-ai-0` 31e43c68b inside it (§26.126), `online/window-style-0` ebe235a4e
(§26.128), `online/factions-1` 46aedf686 (§26.129), `online/house-build-0` af4e5ac19
(§26.130, §26.131), `online/offline-body-0` 845f17fee (§26.132) and
`online/event-manager-0` 0da5fecb3 (§26.133). `online/server-lean-0` is the one other
branch not in `p1-server`: an older state of lean-1, left out. **Protocol 198**, schema 16.

**The merges**: this file in every one (the sections renumbered, the code's notes with
them); `nvf-net`'s protocol number (factions-1 and house-build-0 both took 197: factions
197, house-build 198, the recorded packets' version byte with it); one list of modules in
`online.rs`. Not seen by git: `World::instance_id` was in `fnv-sim` twice (both parent
ports brought it), and `hdr.rs` lacked the `windows` crate (its branch was checked on
Linux only). As §26.125 says, our own texture side cap and the recovery from a full GPU
memory are gone: the parent's texture budget stands in their place.

Clippy -D warnings for both workspaces, `--release` builds only, no engine test suite (the
owner's standing choice); `nvf-net`'s own tests were run (109, the recorded packets among
them). The live check ran copies of the owner's `server.toml` and database on another port
(schema 15 to 16 on it) and two real clients at 1280x720 over the agent bridge. All below
is [observed] on those runs (Ryzen 5 5600, RTX 4060).

**Frame times.** The server, 9 net bots, 30 ticks, two runs of 2.5 minutes each: work per
tick 9.52 and 9.71 ms before (`p1-server`'s code), 9.12 and 9.07 ms now (95 %: 10.6/11.4
to 10.1/10.2); idle 5.5 to 5.7 ms. A client at the default settings in the same spot of
Goodsprings: about 70-76 frames a second before, 98-103 now; GPU memory 1.5 GB in both.

**Passed**:

- The server: no window and no GPU, no panic, clean stops, `restart` with both clients
  waiting for it and logged in again by themselves.
- The graphics rows, each after a restart: SSGI, volumetric clouds and light, reflections,
  occlusion culling, bloom (about 92 a second together); ray-traced bounce light and lamp
  shadows, outdoors and in a room; HDR on an SDR screen; Texture size Half (1.3 GB);
  Adaptive quality, TAA; the fuller fire beside the old one. Physical lighting is greyed
  here (no material pack under `textures\pbr`); forced on by the command line it draws.
- Window style and factions: the F6 window by mouse clicks and keys; founding for 100
  caps; the treasury by the window and by `/faction`, with each refusal; the faction's
  chat seen by its members, `<ravens>` over the head; all kept over two restarts.
- Houses: buying, inviting, `/build`'s list, refused outside, the F8 mode (preview, turn,
  Enter), seen by the other client, a guest's take refused and nothing taken away while a
  container is full, contents kept over a restart, half the price back.
- The events' manager: two runs then `finished`, `needs` followed, the state kept over
  restarts, `events`, `event reset`; the bunker as before.
- The bodies: held 60 s (the check's setting), longer after a fight, the log-in takes it up
  where it stands; after the fix below the other client sees it 10 and 45 s after its
  player closed the game, with its name and faction, and no more once its time is over. A
  player that is dead when it leaves has no body, as designed.
- NPCs: radscorpions, ghouls, coyotes and settlers fight, take cover and strike; a walk of
  21,000 units over the navmesh.

**Fixed in the batch**: a body that stays was drawn for the others for two seconds only.
The server passed nothing on for a player that had gone, and a game takes one it does not
hear for out of hearing. It now repeats the body's last state twice a second and its look
every two (`nvf_net::net::Session::show_bodies`), and numbers what it passes on itself.

**Found, left as it is**:

- A game that died without a goodbye (a crash, a killed process) and is started again
  while its session is held comes back as that session: the server does not answer its
  log-in ("logged in already", `accounts`), so the join never finishes: a black picture,
  no controls, until the body's time is over and the game is started once more. The code
  is `p1-server`'s; the bodies make the time longer (180 s for 120 s). A game closed by
  its window is not touched by it.
- The F8 panel's first line runs out of its frame on the right, and the panel lies over
  the corner notices.
- With changed graphics rows the first start may show objects white for a while: the
  loading screen gives up on the pipelines after 15 s.
- `spawn <form> 2` answers with the same reference twice.

**Not checked**: hover and the wheel with a hand's mouse; a treasury taken from by an
officer, disbanding one with caps in it; HDR on an HDR screen; Physical lighting with a
pack; a body killed and its bag looted; more than 9 bots.

### 26.135 A faction's treasury only at a bank, and a faction's vault (2026-12-14, online/faction-bank-0)

The owner, 2026-12-14: "the faction's treasury is reached only through the bank; a faction's
vault is needed too". Branch `online/faction-bank-0` from `online/p1-server` 660dd5075
(batch 11). **No protocol change** (198): the bank's pages and a vault's view are what the
server sends already. **No schema change** (16). [design] throughout; clippy and the unit
tests only, no build and no live check (batch testing).

**The treasury moves to the bank.** The factions' window no longer has Treasury and its
page (§26.129); it reads `Treasury: N caps (kept at a bank)`. The chat's `/faction deposit`
and `/faction withdraw` answer that the treasury and the vault are at a bank. A bank
terminal's or a banker's main page has a row **Faction treasury** for one of a faction
(`terminals::main_rows`: Deposit, Withdraw, Transfer, Statement, [Vault], Faction
treasury, [Faction vault], Exit; the rows are numbered by that list now, not fixed). Its
page reads the faction, the member's rank, the sum and the last ins and outs, and has
**Put caps in** (anyone of it) and **Take caps out** (the ranks of `[faction]
treasury-withdraw`; for the others greyed, with a line saying so). Each leads to the
bank's own amounts page (the presets, All, Other amount) and moves the caps as before:
one operation on the player's caps, the figure and the log line written at once
(`Factions::bank_move`, the logic of §26.129 moved out of the window), no fee. The
members in the world are told of each. The usual bank checks hold: within reach of the
terminal or the banker, not in combat, one command at a time.

**A faction's vault.** A banker's main page has **Faction vault** under Faction treasury
for one of a faction. It opens that bank's vault container near the banker as the
player's own Vault does, and the player sees the faction's vault there, not its own,
until it closes the menu (`stash::Stashes::faction_vaults`, by session and container).
It is the bank's `Holder::Vault` of the account `factions::vault_account(id)`: the
faction's number with the top bit set, which no character's public id reaches, so it is
kept, loaded and committed as any vault is (`items`, owner kind `vault`,
`<account>:<bank>`), with the bank's limits (`vault-stacks`, `vault-weight`, no caps, no
quest items). Each bank has its own, as a player's does (the owner's rule of 2026-12-09
for personal vaults, followed here). Anyone of the faction puts in; taking out is for
the ranks of `treasury-withdraw` (a refused take gets a notice and the item back). A
player put out of the faction while the vault is open can neither see nor move it from
its next command on.

**Disbanding.** The leader cannot disband a faction whose vault holds anything: the
window says at which banks to empty it first. The operator's `faction disband` goes on
and says that the items stay kept under the vault's account (the console and the log
name it). The treasury still goes to the leader as before.

**Defaults taken, the owner's to change**: one vault per faction per bank (not one shared
by every bank); the personal vault's limits; the same ranks take items as take caps;
none of it in the factions' window.

**A batch must check**: as a member, an officer and the leader at a bank terminal and at
a banker: the main page's rows (a terminal has Faction treasury and no Faction vault),
Put caps in and Take caps out (and a member's greyed Take), the caps on the player and
the sum after a rejoin; the faction's vault at a banker: put an item in as a member, take
it as an officer, a member's take refused with the notice; the personal Vault at the same
banker still the player's own after closing the faction's; the factions' window without
Treasury; `/faction deposit 5` answered; disband refused while the vault holds an item;
`treasury-withdraw = 'leader'`.

### 26.136 The placing mode's look: an outline, green or red, and a bar of cards (2026-12-14, online/build-ui-0)

The owner, 2026-12-14, after batch 11's check of §26.131: "an outline while building,
and a handsome interface, for example as in Fallout 4". Branch `online/build-ui-0` (from
`online/p1-server` 660dd5075; **protocol 199**, no schema change). Clippy and the unit
tests only, never run: what a batch must look at is at the end. The reference picture
was a workshop's bar; its manner only is taken (a path of categories, a row of cards
with the chosen one in the middle, an outline on the thing), in this game's own words,
the HUD's colour and our own shapes. [design] throughout.

**The protocol** (199; `repl::House`, kind 17): `BuildItem` carries its `category` (its
levels parted by " > ", 40 bytes); `Mine { cells }`, server to client, the houses'
interior cells this player builds in (its own; every owned one for an admin), told when
they change (`housing::homes_of`).

**The catalogue's file** takes `category = 'Furniture > Beds'` (empty: `Other`); the
template sorts its 14 things into Storage, Furniture > Beds, Furniture > Seats,
Furniture > Tables and Decor.

**The outline** (nvf-play `online::build::outline`): the box round the preview's model
(its model's bounds, turned with it) and its footprint on the surface it stands on, with
a short line the way it faces, drawn as lines over everything (a gizmo group of its own,
depth bias -1). Green where the thing may stand, red where this game expects the server
to refuse it: not a house this player builds in (`Mine`), within 100 units of a door
that leads out, or in something (its box, drawn in 3 units each side and lifted 3 off
the surface, overlaps any collider but the ground and this player: a wall, a built
thing, a placed one, another player's capsule). The server judges again on Enter, as
before; a red Enter is still sent, except in another thing, which the server cannot see
(§26.137).

**The bar** (bottom of the view, 62 percent of its width): a dark band with lit edges;
over it the category as a path ("BUILD > FURNITURE > BEDS") and "n of m" at its right;
in it up to five cards of the category, the chosen one in the middle, larger, filled and
framed bright with a tick under it, the others smaller and dim, each with the thing's
name (cut to fit) and its price; under it the keys. The old panel at the top (which ran
out of its frame and lay over the corner notices, §26.134) is gone. Over the preview in
the world: the thing's name and price, and why it may not stand there, in the outline's
colour. Keys: Left and Right choose within the category, Page Up and Page Down change the
category, Up and Down turn, Enter builds, Delete takes away, F8 closes.

**Not done**: the cards carry words, no picture of the thing (a picture needs a camera
drawing each model into an image: a later step once the look is seen); the preview's own
surfaces are not tinted, the outline is the box; the box is the model's bounds, so a
thing whose bounds are much larger than it (a lamp's light) shows a large box; the check
is this game's, the server does not check overlaps (it has no player's physics for it).

**A batch must look at**: the bar's place and size at 1280x720 and a wide view; the
cards, the path, the keys line fitting; green on a free floor, red against a wall, at the
door, outside one's house; the label over the thing following it; Page Up/Down and the
categories of the template; an admin sees green in any owned house.

### 26.137 Batch 12: the faction's bank and the placing mode's look (2026-12-14, online/batch-12)

`online/faction-bank-0` (§26.135) and `online/build-ui-0` (§26.136) merged on
`online/p1-server` 660dd5075. Protocol 199, schema 16 (as before). One release build, a
server with two windowed clients driven by the agent bridge.

**Found by the live check and mended here:**

- The Faction treasury page told its ledger as a note, which a client shows instead of
  the rows: Put caps in, Take caps out and Back could not be reached. The ledger's last
  five lines are in the page's text now, and the answers are shorter (the last line of
  the terminal was cut).
- A refused take or put left a phantom item in the open vault's menu. The container's
  view is sent again to that player, with words of its own for each refusal.
- A bed and a couch have their model's origin in the middle: they sank half their height
  into the floor and were always red. The box's bottom stands on the surface now.
- The bar of cards lay over the HP and AP meters, and the chosen card was off the middle.
  It stands between them, its cards evenly spaced; the LEVEL UP notice and the "E) ..."
  prompt stay away while the mode is open.
- A reference the server makes while its cell is loaded (`Value::Exists`) got no
  collision until the next visit, since §26.131: a thing just built was walked through,
  the placing check did not see it and Delete aimed past it. It is told to the physics
  (`RefChanged`) now.
- The server cannot see overlaps, so Enter built a thing in another one though the
  outline was red. This game does not ask for it any more.
- Delete finds a thing that has no collision at all (a rug) within 60 units of where the
  crosshair's line ends.

**Passed**: the pages of a leader, an officer and a member at a terminal and a banker;
caps put in and taken out; the faction's vault against the personal one; a member's take
refused; disband refused while the vault holds an item; everything kept over a server
restart; the outline's three reasons, turning, the categories, building, the refusal
without caps.

**Not checked**: `treasury-withdraw = 'leader'`, a member's greyed Take after the page's
change, the bar in a very wide or narrow view.

**Open**: `/build bed` as a chat command still places the model's origin on the floor
(the server has no model's box), so use the mode for beds and couches; the LEVEL UP
notice overlaps the "E) ..." prompt outside the mode (older); disband's refusal names the
vault by its raw id.

**Checked again on the last build** (ca3f3d45c): a desk built and at once aimed at by its
collision, a second Enter on it not sent, Delete gives half the price back (nine things
and a rug); a refused put of caps into the faction's vault leaves the list right and says
only why; nine netbots beside the two clients for a minute at 30 fps, 12 ms of work a
tick; a clean stop, no panic. Test build and zip: ca3f3d45c.

### 26.138 No "+n XP" in the corner, and help said in the chat (2026-12-14, online/xp-help-chat-0)

The owner, 2026-12-14: the message about XP at the top left should go, and the commands'
help should come in the chat.

- **XP**: a player's game no longer puts "+n XP" in the corner messages (top left) for
  the server's kill credit, an event's reward or a script's change
  (`nvf_play::online::progress`). The XP meter (right, above the action points) still
  shows every rise, and the level-up notice (§26.30) is untouched: it comes from the XP
  meter, not from the corner. The client's log keeps its `online: ... +n XP` lines. Solo
  play is unchanged (it never used this path).
- **Help in the chat**: `online::chat::help` sends text as chat lines from "Server" to the
  asker alone (the same way the admins' `/xp`, `/perk`... already answered, §26.66). A
  chat line holds 200 bytes (`repl::CHAT_MAX`), so a longer help is cut after a comma (or
  a space) into more lines; nothing is lost. What goes there now instead of a notice:
  the commands' list (`/help` or any unknown `/word`: the admins' `CHAT_HELP` and the
  scripts' commands; a player's scripts' commands), `party.usage`, `house.usage`,
  `build.usage` and `/build`'s list of things (5 a line), `bank.pay-usage`, and `/f`
  without words. Every other answer (done, refused, too far...) stays a notice.
- No protocol or schema change (`Chat::Line` as it was); the lang files unchanged.

**To check in a batch**: an XP gain online shows only the meter on the right, nothing top
left, and LEVEL UP still comes; `/help` (admin and not), `/party x`, `/house x`, `/build`,
`/build x`, `/pay`, `/f` answer in the chat as "Server" lines; a Russian client's help
fits (no line cut mid-letter).

### 26.139 An admin's teleport: to a place, to a player, a player brought (2026-12-14, online/admin-tp-0)

The owner asked for admin commands to teleport "to a location, to a player". No protocol
change, no schema change: the trip is the `Life::SpawnAt` with no kit a script's
`teleport` (§26.63) and a house's put-out already send. The number of this section is
this branch's: a batch gives it the next free one.

- **Console** (and the server window): `tp <player> <where>`.
- **Chat**, admins only (`roles::is_admin`, as `/xp`; others get the usual refusal):
  `/tp <where>` (the admin itself), `/tp @<player> <where>` (another player), `/tp
  @<player>` and `/goto <player>` (the admin to that player), `/bring <player>` (that
  player to the admin). The answer comes in the admin's chat as the other commands'; the
  moved player sees the notice "An admin moved you". Both are in the chat's `/help` list
  and the console's `help`.
- **`<where>`** (`server::teleport`), tried in this order: `@<player>` (beside it, as a
  fast travel to an online player lands); `x y z` (in the moved player's own place, its
  interior or worldspace; the arrival rule settles the feet); a cell's Editor ID or
  FormID (where the console's `coc` arrives: its marker, else a door's arrival into it);
  a placed reference's Editor ID or FormID (`0x` or eight digits; a map marker: its
  linked reference); a map marker's name as the World Map shows it; a cell's name (any
  case; the start of one name when only one starts so, else the candidates are named).
- **The server decides** [design]: it works the place out, tells the game, and its
  authority takes the arrival there (`Authority::expect`), as for a respawn. Nothing falls
  back to the server's start place: every place is a player's, a cell's, a reference's or
  a marker's.
- **Refused**: a dead player (a `SpawnAt` brings a dead game back: the respawn's work),
  a player to itself, a player not in the world yet, a name that fits more than one.
- **Log**: `admin: <name> teleported to <what> (x, y, z) by admin <account>` (or `by the
  server's operator`).

Not done [design]: a teleport into another player's house is not stopped (the house's own
round may put a guest out again, §26.104); a worldspace's grid square (`cow`) is not taken,
coordinates are in the player's own worldspace only.

Checked here: clippy -D warnings (nvforever, nvf-play); the module's tests written, not
run (the game's test binary is not linked in the cloud). **For the batch's live check**:
an admin and a second client (or a netbot): `/tp GSProspectorSaloon` (cell Editor ID),
`/tp goodsprings` (map marker), `/tp 0 0 0`-style coordinates where the admin stands,
`/goto <other>`, `/bring <other>`, `/tp @<other> Primm`; at the console `tp <player>
@<other>`; a non-admin's `/tp` refused; a dead player refused; the arrival not pulled back
by the authority (no "pulled back" line in the server log).

### 26.140 The placing mode's selecting mode, and the house's own things taken out of sight (2026-12-14, online/build-select-0)

The owner, 2026-12-14, after batch 12: "a mode of its own in the building mode to select
the things already placed, so they are easier to take away; and the things that were in
the building at first should be removable too". Branch `online/build-select-0` (from
`online/batch-12` 69a1fa5e6; no protocol change, no schema change: a meta of its own).
Clippy and unit tests only, never run. [design] throughout.

**The selecting mode** (nvf-play `online::build`): Tab, while the placing mode (F8) is
open, goes to it and back. No preview; what the crosshair's line meets first in the
cell (or, the line ending on the floor, the thing with no collision lying nearest, a rug)
is picked and outlined by its base's box (OBND), turned and scaled as it stands: yellow
when Delete takes it, red when it stays. The bar holds one wide card: the thing's name
and what Delete does ("Built here: part of its price back", "The house's own: can be
hidden", "Stays where it is"); the keys line names Delete only when it does something.
Delete sends `repl::House::Remove` as before, naming the picked reference.

**The house's own things** (nvforever `server::building`): a `remove` naming a reference
the plugins placed in the owner's house (within 600 units of the owner) hides it when
`nvf_play::online::build::hideable` allows it (both sides ask the same function):
furniture, a container (emptied first), a movable static, a light with a model, or a
static whose model lies under `clutter\` or `furniture\`; never a wall or floor (other
statics), a door, an activator, a base with a script, a reference with an enable parent,
a teleport, or one of a cell's persistent references. Hidden = switched off
(`World::set_enabled(false)`, replicated as every enable change is, so no game draws or
collides with it), kept in the meta `build-hidden` and switched off again at every start
whatever the snapshot holds. At most `max-hidden` (100) a house. Nothing paid or given
back. `/build restore` shows the house's hidden things again; the house's having no
owner any more (sold, lost) does the same, so the next owner gets the house as the
plugins made it. `/build info` counts them.

**Not done**: the box is the base's OBND, not the model's own; a thing hidden is not
listed anywhere to bring back one by one (restore brings all); the selecting mode does
not move or turn a thing yet (still `/build turn`/`move`).

**A batch must look at**: Tab in and out; yellow/red outline on a built thing, a chair
of the house, a wall, the door; Delete on a built thing (caps back), on a chair of the
house (gone for a second player too, stays gone after a restart), on a full container
(refused), on a wall (nothing sent); `/build restore`; `/house sell` shows them again.

### 26.141 Quick slots cost Action Points, healing items wait (2026-12-14, online/quick-slot-ap-0)

The owner, 2026-12-14: "AP should be spent on the quick slot, and stimpaks should have a
cooldown, so stimpaks cannot simply be clicked from the quick slot". Branch
`online/quick-slot-ap-0` (from `online/batch-12` 69a1fa5e6, as batch 12 is not yet in
`online/p1-server`; **protocol 200**, no schema change). Clippy and the unit tests only,
never run: what a batch must look at is at the end. [design] throughout but where tagged.

**The rules** (`server.toml` `[world]`, or the options): `quick-use-ap = 15`
(`--quick-use-ap`, 0 to 1000, 0 free): the Action Points an aid item (an ALCH: a chem, a
Stimpak, food, a drink) used from a quick slot (a number key, the weapon wheel, the mouse
wheel's step) costs; with fewer it is not used. Weapons and apparel from a slot cost none.
`heal-cooldown-seconds = 10` (`--heal-cooldown-seconds`, 0 to 600, 0 none): how long after
one **healing item** the next can be used, from a slot or the Pip-Boy (its inventory, its
glance, the CND page's hints). A healing item: its ingestible has the Medicine flag
[documented: schemas/fnv/objects.json ALCH.ENIT.flags bit 2] and its effects restore
health or a limb for that character (`fnv_game::Game::aid_preview`): Stimpak, Super
Stimpak, Doctor's Bag, Healing Powder, Hydra; not RadAway, food or other chems. One wait
for them all: another healing item does not skip it. The defaults are ours: 15 AP lets a
character with full AP use some five aid items in a row.

**The protocol** (200): `intent::QUICK` (6), client to server, `(QUICK, form, 1)` sent at
once when an aid item is used from a quick slot, ahead of the use itself (which the
items' watch tells a second later as ever, `intent::USE`). `repl::Effect::QuickUse { ap,
cooldown_ms }` (record 15), server to each player in an item of its own with the
Standing and TagRange (`standing`); a game before 200 drops it.

**The player's game** (nvf-play `online::quick_use`): with the server's word, a slot's aid
item asks first; too few AP (the player's AP actor value) or a healing item still waiting
gives the refusal sound and a line in the corner ("Stimpak: wait 7 s more before the next
healing item.", "...: not enough Action Points (15 needed, 9 left).", our words) and
nothing is used. A use taken spends the AP in the game (they come back as any AP do)
and is noted for the server. Any use of a healing item (`ItemUsed`) starts the wait; the
Pip-Boy's inventory, its glance and the CND page refuse a healing item while it runs.
Off a server none of this exists (a single-player game is unchanged).

**The server** (`online::server::quick_use`, `characters::server_holdings`): judges every
ALCH use again on its own count. A quick use (a QUICK word within 10 s) costs the AP from
a count of what the player's quick uses spent, coming back at `fActionPointsRestoreRate`
× the stand-in's full AP a second; a use it cannot pay (3 AP of slack) is refused. A
healing item within the wait (1.5 s shorter on the server, for the uses' travel) is
refused. Of a use of several, as many as allowed are taken. A refused use is not taken on
the stand-in: the player's game is told the server's count of the item and its health at
once (`CharDelta`), and a notice in its language (`quick.no-ap`, `quick.cooldown`,
server/lang). Log: `quick use: ...`.

**Limits**: the server counts only the quick uses' AP; VATS and sprinting spend AP in the
player's game alone, so the server is more lenient than an honest game (a modded game
that never sends QUICK pays no AP on the server, but cannot beat the healing wait, which
needs no word from the game). Stand-in perks that change AP regeneration are not counted
(the slack covers small ones).

**A batch must look at**: Stimpak from a number key twice within 10 s (second refused,
corner line, no item lost, health unchanged); the same from the Pip-Boy; Stimpak then
Super Stimpak (refused); RadAway right after a Stimpak (used); a chem from a slot with
AP under 15 (refused) and after sprinting the AP down; the AP bar falling 15 on a slot
use; a netbot `use` of Stimpaks twice in a second (server refuses the second, log
`quick use:`); a game that leaves and comes back (rules told again); `quick-use-ap = 0`
and `heal-cooldown-seconds = 0` (no limits).

### 26.142 Batch 13: help in the chat, admin teleport, selecting mode, quick slots (2026-12-14, online/batch-13)

`online/batch-12` 69a1fa5e6 plus `online/xp-help-chat-0` (26.138), `online/build-select-0`
(26.140), `online/quick-slot-ap-0` (26.141) and `online/admin-tp-0` (26.139). **Protocol
200**, schema 16 as before. Conflicts only in this file and `server/lang` (both sides kept).
One release build of the merge, one after the fixes; live with a server and two game
clients, the owner's load order. Clippy only, no cargo tests run. Test build and zip: 7fae284c5.

**Found live and fixed** (7fae284c5):
- The server dropped every intents message that held a QUICK word: the codec's limit of
  kinds was still MODS. The player's AP fell but the server counted none, and uses in the
  same message were lost.
- Tab in the placing mode opened the Pip-Boy as well: the press is now taken.
- A nameless thing showed as `0x...` in the selecting bar: it is called by its model's file.
- A long help line ran off the screen: the chat's help breaks at 90 characters.
- `god-mode=1` left in a player's own settings made quick slots free and hid damage taken:
  on a server only the server's word counts.

**Passed**: `/xp` and a kill show the meter alone, nothing in the top left; `/help` and wrong
commands answered in the chat; `/tp` to a cell, a map marker, coordinates, a player, `/goto`,
`/bring`, from the console too; refused for a dead player, oneself, an ambiguous name, a
player who is no admin; AP falls 15 a quick use, refused under 15; the second Stimpak refused
with the seconds left, RadAway after it used; the client's item counts stay the server's;
selecting, Delete on a built thing (half its price back) and on the house's own (gone for both
players, no collision), kept through a restart, `/build restore` brings it back for both.

**Not checked live**: the server's own refusal of a modded game's second Stimpak (netbot has
no quick use; unit tests only), the Pip-Boy's refusal, the two keys at 0.

**Open**:
- Things lying on a hidden thing stay in the air. The selecting box is the base's bounds,
  larger than the model for beds and couches.
- `/tp x y z` means the place the player is in: in an interior, that interior's coordinates.
- After a teleport inside the same world one late move of the old place is refused (a log
  line, no pull-back).
- `/help` does not list the players' built-in commands (`/party`, `/pay`, `/build`, ...).
- `/god`: the player's game spends no ammunition, the server does, and a few seconds after
  the fight the server's count is taken.
- A hard rejoin straight after a crash can still give a black screen (26.134).

### 26.143 A player killed by its own hurt comes back (2026-12-14, online/self-kill-respawn-0)

The owner, 2026-12-14: a player that kills itself with its own damage cannot respawn.

**Why** [observed in the code]: a player's own hit on itself (its grenade's or mine's blast,
its own shot's) is its game's alone (`nvf_play::combat::hit_actor` takes it on the player
and relays nothing), as are a fire's or an effect's hurts; the server hears them only as
`Progress::Hurt`, told each look of the client's holdings (`online::characters`,
`client_holdings`). That look told hurts only while the player lived: the hurt that killed it
was never told. Its game was dead (the death screen and its count), the server's stand-in
still had health, so the server never said `Life::Body` and never brought it back
(`online::life` starts a death only from the stand-in's health; `Life::Fell` is a hint).

**Fixed**:

- The client tells the hurt that killed once a death (`Kept::death_hurt_told`, cleared once
  it is up again). A death the server's own hit explains (its fall excused) tells nothing,
  as before; one of its own world tells `HURT_MAX` (500): the two healths may part by a few
  points, and a hurt just short of the stand-in's would leave it standing. No more than any
  hurt may claim already, so a client gets no new power: a death it chooses it could already
  have by its own grenade. Log: `holdings: this player died of a hurt of its own world: the
  server is told`; the server then logs its usual `life: ... died`.
- The server takes no hurt on a dead stand-in: a hurt late from before a death would
  otherwise hurt the player again once it is up (with `respawn-seconds` as short as 1).

No protocol or schema change. Clippy only; waits for a batch.

**Live check for the batch**: kill oneself with a frag grenade at one's feet (and a
mine): the death screen counts down and the player comes back at the nearest spawn point,
its things in its body; the same with `respawn-seconds = 1`; a death by an NPC and by
another player as before (one `died` line, no `hurt by its world` after it); a fall to
death as before. Not fixed here: a player in `/god` still dies in its own game of its own
grenade (seen in batch 7) while the server's stand-in is kept whole, so it stays dead: its
own task.

### 26.144 NPCs seen far off that go when a player comes near, and a copy left at a door (2026-12-15, online/npc-ghosts-0)

The owner's report of 2026-12-15: an NPC seen far off is gone when the player walks up to
it; and an NPC stands at a door, no hit on it does anything, and outside it stands again,
"real" this time. Both are copies the player's own game draws that the server's world does
not have there. Found in the code, not reproduced live [hypothesis until the batch's
check].

**Far off.** A player's game draws the cells 2 each way round its own (5 x 5, up to about
12,000 units along an axis, 17,000 across a corner), and the server simulates the same
square round each player (`areas`, 5 x 5). But the server sent a player its NPCs only
within 9,000 units (`replication::REACH`), and a player's game hid its own actors the
server did not send only within 3,000 units (`HIDE_REACH`). Between, an actor stood
where the player's own game had it (its save, its plugin; no AI of its own runs online),
which the server's world may not have there at all (dead, moved, in another place). Once
the player came within 3,000 units, it was hidden. Now:

- the server sends a player every NPC in that square (`npc_near`: within `REACH` or in the
  square, `AREA_CELLS` = 2, the cells of `areas::AROUND`);
- a player's game hides its own actor that the server did not send for `HIDE_AFTER` (3 s)
  anywhere in that square, and indoors in the whole interior, in its own space only
  (`not_in_hosts_world`, `Near`). Such a copy now goes far off, a few seconds after its
  cell is loaded, not in front of the player.

In the Freeside worldspaces a player's game draws 4 cells each way (`FREESIDE_RADIUS`),
the server simulates 2: the ring beyond is still the player's own copies (not changed).

**At a door.** An NPC that went through a load door into another space was sent only to
the players of its new space (`npc_near` matches the state's space); the server goes on
sending one it stopped drawing for `NPC_LINGER` from where its AI has it, but in the new
space too. The players it left were told nothing: their copy stood where it was last
sent (at the door), was forgotten after `NPC_FORGET`, and was hidden as unheard only after
`HIDE_AFTER` more, if near enough. A hit on that copy went to the server, whose NPC was
on the other side of the door. Now the server notes an NPC whose space changed
(`HostStream::take_npcs`, `left`: the space it left, where it stood there, when) and goes
on sending its states for `LEFT_KEEP` (3 s) to the players for whom it was near in the
space it left (`npc_for`). Their game takes the new space as it took Jeannie May's
(`place_like_host`: another interior is that interior; another worldspace is left to the
drawing, `residents::Core::follow`), so the copy leaves with it. Logged on the server:
`online: <ref> went from space <a> into <b>: the players there are told for 3 s`.

No protocol or schema change (the same states, sent to more players). Unit test
`what_the_server_does_not_send_in_its_square_is_hidden`.

**Live check for the batch**: a client walks towards NPCs 10,000-12,000 units off (open
desert near Goodsprings, or the Mojave Outpost): none goes as the player comes near; the
client log's `is not in the host's world here: hidden` lines come early, far off. An NPC
that goes through a door (Goodsprings' Prospector Saloon at its hours, or one led through
by `bring`): inside, its copy goes with it at the door (the server's `went from space`
line), no copy stays; outside, it is there and takes hits. Watch the server's tick with 10
netbots (more NPCs sent per player: those 9,000-12,000 units off, at the far pose rate).

### 26.145 Voice chat between the players, with their mouths moving (2026-12-15, online/voip-0)

The owner asked (2026-12-15) how hard voice chat with lip animation would be, then for it,
with a server option to have it or not. NVForever's own feature: the original game has none,
so nothing here is a parity target [design]. (26.141 on its own branch, renumbered in batch 14.)

**The server** (`online::voice`). `--voice on|off` (`voice` in `server.toml`, on by default)
and `--voice-range` (`voice-range`, 2500 units, about 35 m). Each player is told both with
its standing (`repl::Effect::Voice`, kind 16, an item of its own). Every 0.5 s
(`HEARING_EVERY`) the server lists for each player the others in the same place within the
range and hands the list to the link (`Session::set_voice`); the link passes each voice
packet on at once, as it comes, by the speaker's public id, to the admitted players listed.
The server never decodes a voice: passing on costs a copy per listener. Voice off: every
packet is dropped. A speaker may send 60 packets a second on average with a burst of 20
(`VOICE_RATE`, `VOICE_BURST`; one every 20 ms is 50); a packet is at most 400 bytes
(`VOICE_MAX`). The console: `mute <player>` (nobody hears its voice; it still hears the
others; kept until `unmute` or a restart), `unmute`, `voice` (the rule, who is muted, the
packets passed on and dropped).

**The wire** (protocol 201; 199 on its own branch, renumbered in batch 14 after batch 13's 200). `Msg::Voice { id, seq, level, frame }`, kind 32: a guest's own
names nobody (the server goes by the address); a frame is sent once, never again: a lost one
is filled in by the listener's decoder. A guest keeps up to 512 heard frames for its game
(`take_voice`), not as events.

**A player's game** (`nvf_play::voice_chat`, `online::voice::voice_client`).

- The microphone through cpal (the sound output's own, `rodio::cpal`), made mono, brought
  to 48 kHz, cleaned of noise by RNNoise (`nnnoiseless`, pure Rust, BSD-3-Clause) in 10 ms
  blocks, brought down to 16 kHz and encoded by Opus (`opus-rs`, a pure-Rust port of
  libopus, BSD-3-Clause: no C compiler or CMake on the build machine) in 20 ms frames at
  20 kbit/s: about 2.5 KB a second while talking, nothing in silence. Its own thread; a
  microphone that fails is tried again every 5 s.
- When it sends: the Audio tab's Voice Chat row: Push to Talk (the default, while the new
  Push to Talk control is held: U or the mouse's fifth button, rebindable), Open Mic (while
  RNNoise hears a voice, 0.3 s after; with Noise Suppression off, while the sound is louder
  than the Open Mic Sensitivity row says) or Off (the microphone closed). Nothing is sent
  but on a server whose voice is on.
- Each frame carries how loud it is (0 to 255, its RMS from -60 dB to 0 dB): a listener
  moves the speaker's mouth by it without decoding it twice.
- Playback: each speaker is a sound of its own in the Voice category's mixer (`audio_out`:
  the Voice and Master volumes count, times the Voice Chat Volume row), 16 kHz stereo,
  decoded as it plays. A jitter buffer starts once 3 frames (60 ms) are in, fills up to 5
  lost frames in a row by Opus' concealment, waits for 3 again when it runs dry, and skips
  on when more than 12 (240 ms) wait. Heard from where the speaker stands: its newest
  state's feet and the mouth's height, only in this player's place; panned as the world's
  sounds are (`sfx::pan_gains`) and fading to nothing at the server's range (full within
  150 units). A speaker not heard for 10 s is let go.
- The mouth: the level of the frame playing now, eased over 60 ms, opens the head's own
  `.tri` mouth morphs (Aah, BigAah, with some Oh and Eh in turn) on the speaker's puppet
  through `FaceMorphs`, which `lips.rs` draws on top of everything else, as the combat face
  does. A whisper keeps the mouth shut. `lips.rs` only moves faces within about 12 m of the
  camera (`IDLE_RELEASE`), so farther mouths stay still [design].

**Settings** (Audio › Voice Chat, docs/settings-reference.md): Voice chat (Off, Push to
talk, Open mic), Microphone (Default or a device), Noise suppression, Voice chat volume,
Open mic sensitivity (greyed but with Open mic). The Push to Talk control is a row of the
Controls tab, as Ping and Emote are.

**Checked**: clippy -D warnings (`nvf-net`, `nvf-play`, `nvforever`, `nvf-settings-layout`);
`nvf-net`'s tests (110, a new one: voice reaches only the listed players, nothing while off,
the burst limit; the recorded packets rewritten for 201); `nvf-settings-layout`'s tests.
Not built or heard yet: the batch's build and live check (two clients and a server, by ear)
are to come. Not done: a player muting another for itself, a talking mark over the name
tag, echo cancellation (headphones are assumed; Push to Talk is the default for it), and
mouths shaped by what is said (visemes) rather than by loudness.

### 26.146 Batch 14: self-kill respawn, NPC copies, voice chat (2026-12-16, online/batch-14)

online/batch-14 = batch 13 (26.142) + online/self-kill-respawn-0 (26.143),
online/npc-ghosts-0 (26.144) and online/voip-0 (26.145). Renumbered on merge: the sections
(26.140, 26.141, 26.141 on their branches), protocol 199 -> 201 (batch 13 is 200), the voice
rule's effect record 15 -> 16 (15 is `QuickUse`); the console word list keeps `tp` with
`mute`/`unmute`/`voice`; golden packets rewritten for 201. Schema 16. One `--release` build;
test build and zip `NVForever-online-test-7001fde1c`, the owner's `server.toml` given
`voice` and `voice-range` after `nametag-range`.

**Live check** (server + two windowed clients, then 10 netbots):

- Voice [observed]: Open mic with noise suppression off sends the room's sound (the
  microphone opens at 48 kHz); the server passed 64 packets on once the two players stood
  together, each client logs `player N is heard`; `mute Tester1` drops its packets (79
  dropped), `unmute` lets them through. Not heard by ear, nor the mouths seen moving.
- Self-kill [observed]: the first try found a player stuck on "Respawning". Its stand-in
  had 260 health on the server to its game's 200 (an old parting, not this batch's), so an
  NPC's last shot, a hit the server sent and the client told nothing of, killed it in its
  game and left the stand-in standing. Fixed: the client tells `HURT_MAX` on every death
  (26.143's code); after it, a frag grenade at the feet: `hurt by its world (0): 500.0`,
  `died ... (the server's word)`, back 20 s later at GoodSprings.
- NPC copies: `is not in the host's world here: hidden` and the server's `went from space
  000DA726 into 00106185` (into the Prospector Saloon) seen; the owner checks the rest.
- 10 netbots for 75 s with the two players: the server's frame 33.6 ms (its 30 fps cap) as
  without them.

**Open**: the stand-in's health above the game's (260 to 200; the client shows `health
260/200` once told the server's); a client's death the server's own hit explains now kills
the stand-in by a world hurt when the two part, so that killer gets no kill; the downed
screen's one "Respawn in 20" line right after a respawn (seen in batch 13's logs too).

### 26.147 Only the server's respawn: the co-op "down" rule kept off the server (2026-12-16, online/online-respawn-0)

The owner, 2026-12-16: the respawn still goes wrong; it looks like old co-op code, only the
online one should work.

**Why** [observed: the owner's game of 2026-12-15, server log 22:17-22:19]: Pavel died in
its game at 22:17:23 (`killed by Player`), told the server (`Life::Fell` and a
`Progress::Hurt` of `HURT_MAX`, 26.143), and the server said `died` only at 22:17:51; a
second death at 22:18:22 was said at 22:19:44, the downed screen on "Respawning" all that
time. The server runs the systems both roles share (`online::add_shared`), and two of them
are the co-op days' puppet rules: `downed_body` set a peer's reference `dead` as its
client's state said `DOWN` (and alive again when it did not), `knockdown_falls` set it dead
while its client lay knocked down (a blast). On the server a peer's reference is its
stand-in, so the client's word marked the stand-in dead there: the server then dropped the
client's hurt (`characters`: no hurt on a dead stand-in, 26.143), its health stayed above
0, and `life` (which starts a death only from the stand-in's health) waited until the next
kept character emptied it.

**Fixed**:

- On the server `downed_body` only notes each player's `down` (`server::far_combat` leaves a
  downed player alone, as before) and never touches a stand-in: no `dead` flag, no death
  hit, no ragdoll. `knockdown_falls` does nothing on the server. A stand-in's death and
  respawn are `life`'s alone (its health, then `heal_whole` at the respawn).
- The client: between the server's `Life::SpawnAt` and getting up behind the loading screen
  the player is still dead for a frame or a few; its downed screen said "Respawn in N" again
  then (and logged a second `you died`): it says "Respawning" now (`Lives::getting_up`).

Clients still draw the others' puppets down and knocked down as before. No protocol or
schema change. Clippy only; waits for a batch.

**Live check for the batch**: two players, `respawn-seconds` 1 and 120: one kills the other
(PvP), an NPC kills one, a frag grenade at one's own feet, a fall: each time the server's
`died` line within a second of the client's `holdings: this player died`, the come-back on
time, no `Respawn in N` line after `You respawned`; a blast that knocks a player down
without killing it: it gets up, the server says no `died`, and its puppet still falls and
gets up on the other's screen.

### 26.148 Status effects over the health piece (2026-12-16, online/status-effects-0)

The owner, 2026-12-16: "over the HP, a panel of status effects, so that it is seen which
effects are on us". `nvf_play::hud_effects` (client only, no protocol change; single
player shows it too): a row of pictures just over the health piece (bottom 161, from the
compass's left), one per source of the player's active effects [design]:

- **Shown**: aid items (ALCH: chems, food, drinks, a Stimpak's healing over time, a
  Stealth Boy), addictions, diseases and poisons (SPEL types 10, 1, 5: the withdrawal),
  and a weapon's effect a hit left (ENCH type 2). Not shown: effects held inactive, a worn
  item's enchantments, abilities (perks, the needs' and radiation's stages: the words
  beside "HP" show those). An aid item whose effects all ended at once (an instant one)
  is left out.
- **Each**: the source's ICON (else its first base effect's), tinted the HUD's colour,
  red when harmful (all its base effects Detrimental, or an addiction, disease, poison or
  weapon effect); no picture: the name's first two letters. Under it the time left (`45s`,
  `3:05`, `2h`; nothing for an addiction, which lasts until cured). Harmful first, then the
  soonest to end; at most 10, the rest as `+n`.
- Hidden with the HUD (Pip-Boy up, kill camera, end views, slideshows) and with the Hide
  HUD key's needs part. The online chat's lines start above the row now
  (`chat::BOTTOM` = the row's top + 8, was 190).
- Log: `hud effects: N shown: <EditorID> <seconds, by tens> [harmful], ...` when the
  row's list changes.

**Online gap** [observed: code, combat audit 2026-12-10]: effects the server puts on the
stand-in only (a weapon's poison or burning from an NPC's or player's hit, §26.73) are not
in the player's own game, so they show no picture; aid items do (the client applies its own
use too, stage 1). Sending those to the client is a later step (a protocol change).

### 26.149 The level-up notice on the right, over AP, with the least text (2026-12-16, online/levelup-right-0)

The owner, 2026-12-16: "the level-up notice must stand on the right above AP, with minimal
text" and "in our common style". The notice of §26.30 changes only in its look and place
(nvf-play `levelup_notice`); what takes the level-up (C, a click, the test aid), the logs
and the server's side are as they were, **no protocol change**. [design] throughout.

- **Place**: its right edge on the AP bracket's end upright (`hud::RIGHT_EDGE_IN`), its
  bottom 3 units over the bracket's top (`hud::AP_TOP`, new: `MARGIN_Y` + the AP piece's
  height). Before: wide, in the middle, 17% over the screen's bottom.
- **Words**: `LEVEL UP` (`LEVEL UP x2` while two wait) and the key `C` in its own framed
  box; the sentence "press C or click here to choose skills and perks" is gone.
- **Look**: the server windows' (§26.128): a dark panel with the amber frame, the word in
  the menus' small face, the key box framed as their buttons; lit under the pointer as
  their pieces. Still hidden in the placing mode.

Verified: clippy -D warnings (nvf-play) [observed]. Not looked at on screen yet (batch):
whether the XP meter's lower line (its amount, 194 units up) touches the notice's top
(197) while both show.

Batch 15 (26.150) [observed, screenshot]: it did: the notice's top was at 194 (157 + 3 +
34), and the meter's `+15` stood on its frame. The notice is 28 high now (the key box 22),
its top at 188, under the amount; moving it up would have covered the amount more.

### 26.150 Batch 15: online respawn only, status effects, level-up on the right (2026-12-16, online/batch-15)

online/batch-15 = online/p1-server 3a2c53a6b (batch 14, 26.146) + online/online-respawn-0
(26.147), online/status-effects-0 (26.148) and online/levelup-right-0 (26.149), merged
without conflicts; no protocol or schema change (protocol 201, schema 16). Clippy -D
warnings clean (nvf-play, nvforever); one `--release` build, then two small rebuilds for
the fixes below. Live check: the server (a copy of the owner's `server.toml`,
`respawn-seconds` 1, then 120) and two windowed clients with the agent bridge, then 10
netbots. Screenshots: `Desktop\NVForever-batch-15-shots`.

**online-respawn (26.147): passed** [observed, logs]. Each death: the server's `died ...
(the server's word)` against the client's `holdings: this player died`:

| death | respawn-seconds | client | server | back |
|---|---|---|---|---|
| PvP: Tester1's frag grenade kills Tester2 | 1 | 52.270 | 52.220 | 1 s |
| own frag grenade at the feet | 1 | 25.839 | 25.894 | 1 s |
| NPC: a spawned Deathclaw | 1 | 19.280 | 19.245 | 1 s |
| own grenade + PvP at once (both die) | 120 | 27.137 / 27.257 | 27.221 / 27.255 | 120 s |
| a fall of 4625 units (console `setpos`) | 120 | 01.868 | 01.939 | 120 s |
| NPC: Deathclaw | 120 | 14.845 | 14.826 | 120 s |

No `Respawn in N` line after `You respawned` in any of them (only `Respawning`). A
knockdown without a death (`player.pushactoraway player 30` in the client's console; a
frag grenade at 200 health did not knock down): no `died` on the server, the other client
logs `is knocked down in its own game: the puppet falls here too` and `is up again here
after the knockdown, 2.4 s after the fall`; screenshots of the puppet down and up. The
fall needed the server's test aid `NVF_SERVER_TEST_ANY_MOVE` (without it the authority
pulls a console lift back, 26.31).

Odd, not fixed: with `respawn-seconds` 1 a death of the player's own world showed
`Respawn in 120` for 0.3 s before the server's word (the client's own guess of the wait);
a knocked-down player gets up face down in its game while its puppet gets up face up on
the other's screen.

**status-effects (26.148): passed after two fixes** [observed, log and screenshots]. The row
shows over the health piece; the chat's lines start above it. Found and fixed (commits on
batch-15):

- Psycho and Jet read `29h`: a chem's second effect is the usage monitor (EFID 0x14F,
  108000 s, aid.rs `USAGE_MONITOR`), and the row took the longest effect. It is left out
  now: `hud effects: 3 shown: WithdrawalBuffout lasting harmful, Psycho 300s, Jet 300s`.
- Two times as wide as `4:55` ran into each other: the step is 50 (was 42), and a time of
  ten minutes or more reads `12m`. After both, with Buffout, Psycho and Jet taken: `hud
  effects: 5 shown: WithdrawalBuffout lasting harmful, WithdrawalPsycho lasting harmful,
  Buffout 240s, Psycho 260s, Jet 260s`, the times apart (`3:57 4:17 4:19`, screenshot).

A Stimpak shows nothing: its healing is at once in FalloutNV.esm (`Health +39.0 at once`),
an instant aid item, left out by the rule (over time only in hardcore, not checked).

**levelup-right (26.149): passed after a fix** [observed]. The notice stands on the right
over AP (`LEVEL UP` and the framed `C`); C opened the level-up menu (`levelup notice: asked
(C)`), the skills and a perk taken, and the server said `Tester1 reached level 2 (the
server's rules)`. The XP meter's amount stood on the notice's frame while both showed:
fixed (26.149's note above), screenshot after the fix.

**10 netbots** (75 s, with the two players): all joined; the server's frame 33.6 ms (its
30 fps cap, max 33.8), work 8.7 ms (max 10.7), 1495 MB, no panic or error. The server's
`bots` command was refused here: this kit's home kept `NetBot<n>` accounts under another
password, so the bots ran by hand under another name (`NVF_NETBOT_NAME`).

**Not checked**: the status row's harmful effects from a server-side hit (26.148's online
gap), a Stimpak in hardcore, `LEVEL UP x2`.

### 26.151 The status effects as a list, after the owner's reference (2026-12-16, online/status-list-0)

The owner, after batch 15 (26.148's row): "the status effects did not come out well",
with a reference picture: a list down the left, each row a picture dark on a filled
amber square, then the effect's name and its time ("Alcohol 1:25"). `hud_effects` now draws
that [design: the reference]:

- One row per source (what is shown and the order are 26.148's): a 30-unit square of the
  HUD's colour with the source's ICON (else its first base effect's) drawn dark on it, or
  the name's first two letters; 10 units on, the name (the record's FULL, so a Russian
  install shows its own words) and 16 units after it the time, in the HUD's colour with a
  dark shadow 1.5 units down and right. Rows 36 apart, from 6 over the health piece
  upwards, at most 8 and a "+n" row (6 since 26.174). All amber, as the reference: harm only orders the rows.
- The time is `m:ss` under an hour (`0:45`, `1:25`, `12:05`), `h:mm:ss` above; none for an
  addiction.
- The chat's lines start 8 over the list's top while there is a list
  (`hud_effects::EffectsTop`, a resource the list sets), at 190 as before without one; 26.148
  had raised them for good.

### 26.152 The level-up notice without its dark panel (2026-12-16, online/levelup-look-0)

The owner, 2026-12-16, after batch 15 (§26.150): the level-up notice "has an ugly black
background", with a reference of a status list: amber words with no ground, each beside an
icon in a filled amber square. So the notice of §26.147 loses its panel and its frame; its
place (right edge on the AP bracket's upright, over the bracket, under the XP amount), what
takes the level-up (C, a click, the test aid), the logs and the server are as they were,
**no protocol change**. [design] throughout.

- **Look**: the key `C` drawn dark in a filled amber square of 22 units, then `LEVEL UP`
  (`LEVEL UP x2`) in amber in the menus' small face, nothing behind them. The whole line
  still takes the click; under the pointer a faint amber light (0.12) shows it.

Verified: clippy -D warnings (nvf-play) [observed]. Not looked at on screen yet (batch):
the words' reading over a bright sky with no ground behind them.

### 26.153 A fast travel on an online server passes no hours: the effects stay (2026-12-16, online/ft-effects-0)

The owner (2026-12-16): "при фаст тревеле эффекты снимаются" (a fast travel takes the
effects off).

**Cause** [observed, code]: a fast travel passes the walk's hours on the player's own game
(`nvf_play::pipboy::data::travel::depart`, fast-travel.md §4): the clock and
`Game::pass_hours`, which runs the active effects on by the seconds of play those hours
stand for (5.5 hours from Goodsprings to Primm at TimeScale 30 is 660 s, past a Psycho's
or a Jet's whole time). Online, `trip_hours` passed none only while another player was on
the glance's map (`OnlineMates`, item 173); on an online server that map holds only the
party (26.84), so a player outside a party travelled as if alone: the effects ran out in
its game, while the server's clock (§11) and its stand-in's effects did not move. The
server's clock came back at once (`take_clock`), the effects did not.

**Fix**: `trip_hours(hours, others, online_server)` passes none on a client of an online
server (`Game::online_services`), alone or not, as the wait menu already refuses there
(`wait.rs`: "an online server's clock runs for every player"). The log says `fast travel:
no time passes: an online server's clock is the server's (the trip would take N hours)`.
Hardcore's needs no longer jump on the trip in the player's game either (the server's
were taken back anyway, 26.31). Co-op and single play keep their rule. Client only, no
protocol or schema change.

**Checked**: clippy `-D warnings` (nvf-play); the unit test `trip_hours(3.5, 0, true)` is
0 (written, not run). **Batch check**: on the online server, alone and in no party, take
Psycho or Jet, fast travel far (Goodsprings to Primm): the status row (26.148) keeps the
effect and its time, and the log has the line above.

### 26.154 An admin's fast flight and invisibility (2026-12-16, online/admin-fly-hide-0)

The owner, 2026-12-16: "a mode for the admin: invisibility, and you can fly fast". Two
modes for an admin, kept by account for the run as godmode is (26.25, `roles`); taking
the admin away ends both. Protocol 202 (`repl::Effect::Admin`, record 17). (Written as
26.152; renumbered 26.154 in batch 16, 26.157.)

- **Commands**: console `fly <player> [on|off|<speed>]` and `hide <player> [on|off]`
  (without a word: switch it); in the chat, for an admin itself, `/fly [on|off|<speed>]`
  and `/hide [on|off]` (`/invis` the same), the answer a notice on its screen. `players`
  shows `fly` (its speed) and `hidden`. The server tells the admin's game its modes in an
  item of its own (`standing`, with Hardcore and godmode; a game before 202 drops it).
- **Flying** [design]: the admin's game turns the console's ToggleCollision on
  (`nvf_play::player::NoClip`: through everything, where the camera looks, no fall) at
  `roles::FLY_SPEED` (5) times its walk and run (`nvf_play::player::FlySpeed`, 1 for
  `tcl`), or the speed given (1 to 20). The server takes every move and every state's
  place of a flying admin (`authority::Authority::flying`, `fly_move`, `fly_place`): no
  speed, wall, rise or hang check, no change of place refused, no fall kept; and for
  `authority::FLY_GRACE` (3 s) after the flight ends, for the states on the way. Flying no
  more, its game puts it on the ground under it (a ray from a step above its feet down
  200000 units), else it falls from where it flew.
- **Invisible** [design]: the server passes the admin's state, look and animations on to
  no other player (`world::share_interest`: it is in nobody's list, and a player with no
  state yet gets a list without it), so their games put its body, name tag and bar away
  as for a player out of hearing (2 s, `OUT_OF_HEARING`); it sees and hears them as
  before. Its stand-in is a ghost on the server while it is invisible (`standing`: no NPC
  detects or fights it, shots pass through it; only the ghosts made so are made plain
  again), and its body does not stay in the world when its game goes (`offline_body`,
  26.132: as a dead one's). It is still in the players' list, its chat lines still carry
  its name, and its voice is still heard (the voice's own range, 26.145) [design: an
  admin who talks means to be heard].
- Log: `roles: <name> flies (x5 its run)` / `walks again` / `is invisible to the other
  players` / `is seen again by...`; `standing: stand-in 0x... is a ghost: its admin is
  invisible`; the admin's game: `standing: flying through everything at x5 the run (the
  server's word)`, `standing: flying no more (the server's word): put on the ground under
  the player`, `authority: player N flies no more: its moves are checked again`.

Checked: clippy (nvf-net, nvf-play, nvforever); the effect's round trip test passes
(nvf-net `effects_round_trip`). Unit tests written for `roles` (only an admin, gone with
the admin, speed clamped) and `authority` (a flight taken, checked again after its grace,
no fall), not run (owner: batch testing).
Not checked live: everything above; for the batch: `/fly` and `/fly 15` across Goodsprings
and down again (no pull back, no fall damage), a second client sees nothing of an
`/hide` admin standing beside it and sees it again after `/hide off`, NPCs ignore it, the
admin logging out while hidden leaves no body.

### 26.155 Safe zones of any area: a trigger box placed in a plugin (2026-12-16, online/safe-zone-area-0)

Owner 2026-12-16: "я бы хотел сделать сейф зоны по площади через триггер или что то такое".
Until now a zone (P6, §9.5) was a whole cell or a sphere round a placed reference, so a
street, a square or a long strip could only be covered by a cell or by several spheres
that spill over its edges.

**What changed** (nvforever `online::zones`, server only, no protocol or schema change):

- **A plugin's zones.** Every placed reference whose own Editor ID, or its base's, starts
  with `NVFSafeZone` (any case) is a safe zone by itself, as `NVFRespawn` makes a spawn
  point (§26.94): no `--safe-zones` line is needed. The zone is the reference's own
  primitive (REFR XPRM, physics.md §4.1): a box or a sphere drawn in the editor, at the
  reference's position, turned with its rotation and scaled with its scale (a script's
  AddPrimitive/SetPrimitiveBound first, as the trigger test reads it). Bounds are half
  extents, the reading collision and triggers already use [hypothesis, physics.md §4.1].
  The name shown is the Editor ID's tail (`NVFSafeZone_Goodsprings` → "Goodsprings", `_` a
  space), else the cell's. A reference without a primitive stands for a 500-unit sphere;
  one initially disabled is left out. In the editor: a trigger box (an activator with a
  box primitive, as the game's own trigger boxes), never a CollisionMarker, whose box is
  an invisible wall that stops players (physics.md §4.1).
- **A `--safe-zones` line naming a reference without a radius** now takes that
  reference's volume when it has a primitive (before: a 500-unit sphere); with a radius
  written it is still a sphere of that radius. `cell:` lines are unchanged.
- **Inside** a volume: a player's feet or a point 64 units over them (a floor's box can
  sit a little over the feet); same worldspace (exterior) or same cell (interior) as the
  reference. Hits between players are dropped and the entering/leaving notices go as
  before.
- Log at the server's start: one line per plugin zone, `zones: safe zone <ref> <EditorID>
  ("<name>") of a plugin, in <cell>: a box WxDxH` (or a sphere), then the total `zones: N
  safe zones (P of plugins by NVFSafeZone*, L listed)`.

**Checked**: clippy (`-p nvforever`), unit tests written for the name rule and a turned
box (not run: clippy only per the batch rule). **Not checked** (for the batch's live
check): a zone placed in the owner's ESP (MPPvPArena.esp or another), a hit across its
edge, the notices on entering and leaving, a box rotated in the editor.

### 26.156 The server's and a player's code in their own folders (2026-12-16, online/split-online-0)

The owner asked (2026-12-16) how well the server and the client are kept apart, then for
the first step of three: put each side's code in its own folder. The systems were already
added by role (`online/server.rs` and `online/client.rs`, §26.1), but 23 of the shared
files under `online/` held both sides' code, 16,400 lines in all [observed].

- **The rule.** An item (function, type, constant) reached only from the server's side
  (`server.rs`, `server/*`) goes to `online/server/<module>.rs`; one reached only from a
  player's side (`client.rs`, `client/*`) to `online/client/<module>.rs`; one both reach,
  or code outside `online/` reaches (`main.rs`, `nvf-play` by name), stays in
  `online/<module>.rs`. Who reaches what was found from the uses, then the compiler. The
  code moved as it was: no logic changed, every item is still there once (2305 names
  before and after).
- **The side's file re-exports the shared one** (`pub(crate) use crate::online::<module>::*`),
  so `server::stash::X` names both the server's and the shared items, and `server.rs`'s
  `stash::share_containers_server` reads as before. A shared item the other file needs is
  `pub(crate)` now (it was private to its module).
- **Moved**: chat, gm, zones, standing, creation, wagers, accounts, life, party,
  plugin_sync, stash, terminals, voice, replication, characters, content_http, plugins,
  leave, keys, resources (split); trade whole to the server (nothing in it was shared);
  faction_tags, houses, script_windows whole to the client. Tests went with their side;
  the stash's, voice's and content server's were split, and two that need both sides
  import the other side's function.
- **Sizes after** [observed]: `online/server/` 23,500 lines, `online/client/` 3,850,
  shared `online/*.rs` 9,400 (was 16,400), `online.rs` 4,700 (not split yet).
- **Not yet**: `online.rs` itself (the module root; its systems `send`, `draw`,
  `stand_ins`, `take_events` run in both roles and branch inside, and its items are reached
  through `use super::*`, so the uses cannot be read off the paths); `characters`'
  `keep_characters` and `replication`'s `replicate`, one system for both roles. Splitting
  those changes logic, so they wait for step 3 (the server's code in a crate of its own).
- **Checked**: `cargo clippy --release --all-targets -p nvforever -- -D warnings` clean
  [observed]. No build or live check (batch testing, owner 2026-12-10). A batch should
  merge this branch last: `online/admin-fly-hide-0` changes `chat.rs`, `replication.rs`,
  `standing.rs` and `state.rs`, whose server code now lives in `server/`.

### 26.157 Batch 16: status list, level-up look, fast travel, admin fly/hide, safe-zone areas, the split (2026-12-17, online/batch-16)

`online/batch-16` = p1-server 6f11acfa9 (§26.150) + `online/status-list-0` (§26.151),
`online/levelup-look-0` (§26.152, came as a bundle from the project), `online/ft-effects-0`
(§26.153), `online/admin-fly-hide-0` (§26.154), `online/split-online-0` (§26.156) and
`online/safe-zone-area-0` (§26.155, asked for after the split was merged, so merged on top).
Protocol 202 (admin-fly-hide's `repl::Effect::Admin`); database schema unchanged (16).
The notes were written as 26.151-26.154 each and are renumbered here, with the code's
citations.

**Conflicts** [observed]: every branch's note at the end of this file (both kept). The
split against admin-fly-hide in `online/chat.rs` and `online/standing.rs`: the split moved
`admin_line`, `standing_server` and `standing_client` to `server/chat.rs`,
`server/standing.rs` and `client/standing.rs`, so admin-fly-hide's `/fly` and `/hide`, the
ghosting of a hidden admin's stand-in, the `Effect::Admin` item and the client's
`admin_modes` (with `LAND_UP`/`LAND_DOWN`) went into those files; the shared files keep the
module notes and `Sent` (now Hardcore, godmode, flying, hidden). safe-zone-area against the
split in `online/zones.rs`: the `Volume` shape, `ESP_ZONE`, `BODY_MIDDLE` and the test in
`zone_at` stay shared (the hit check reaches it); `zone_name`, `volume_of`, `ref_zone`, the
plugins' zones in `safe_zones_server` and its tests went to `server/zones.rs`. clippy
`-D warnings` (nvforever, nvf-play, nvf-net) clean after each [observed].

**Live check** (one `--release` build, code 3c62581c8; a server with a copy of the owner's
server.toml, two windowed clients Tester1/Tester2 with the agent bridge, 10 netbots for 10
minutes; screenshots in Desktop\NVForever-batch-16-shots) [observed]:

| task | result | evidence |
|---|---|---|
| status list (§26.151) | PASS | Psycho, Jet, Beer used: `hud effects: 6 shown: WithdrawalBuffout lasting harmful, ..., Beer 240s, Psycho 280s, Jet 280s`; amber squares, name, `m:ss`; the chat's lines over the list (status-list-chat.png) |
| level-up look (§26.152) | PASS | `C` in an amber square and LEVEL UP, no panel; against bright clouds still read by its dark edge (levelup-sky.png, levelup-sky-zoom.png); amber on pale cloud is the weakest case |
| fast travel (§26.153) | PASS | Tester2 alone, no party, Psycho and Jet, Goodsprings to Hidden Valley (55121 units): `fast travel: no time passes: an online server's clock is the server's (the trip would take 5.29 hours)`, after it `hud effects: 2 shown: Psycho 100s, Jet 100s` (real time only). It then died to the valley's bark scorpions, which ended the effects (no screenshot of the arrival) |
| admin fly/hide (§26.154) | PASS | `/fly`: 4500 units in 3 s, x5; `/fly 15`: 10400 units in 2 s, the server's feet the same, no pull back (fly-x5-air.png); `/fly off`: `put on the ground under the player`, 900 units down, no damage (fly-off-landed.png). `/hide`: the other client sees nothing of it, again after `/hide off` (hide-strip.png), the stand-in a ghost, still in the players' list, its chat line carries its name; logged out while hidden: no `offline body` line (a seen one's: `its body stays for 60 s`). A non-admin's `/fly`, `/hide`: refused (the commands' list). Not checked: NPCs ignoring it in a fight |
| safe-zone areas (§26.155) | PASS (listed refs) | no zone in a plugin yet; `safe-zones.txt` with `0x00124125 Trigger Box` (a DefaultDisableLinkTrigger box 626 units from the mailbox) and `0x00107583 Mailbox` (no primitive: 500-unit sphere): `zones: 2 safe zones (0 of plugins by NVFSafeZone*, 2 listed)`; at the trigger's place the notice `Safe zone: Trigger Box` (out of the sphere: the box's own volume), a PvP hit there `dropped in the safe zone Trigger Box`, at the mailbox `... Mailbox`; out of both `You left the safe zone.` and the hit lands (4.9). Not checked: an `NVFSafeZone*` reference in a plugin, a rotated box |
| split (§26.156) | PASS | server starts, NVF-STATUS each second, chat, `give`, 12 players at 30 fps (min 21) for 10 min, every client and the server exit normally, no new errors (the one ERROR, `ClearColor` sub app, is in batch 15's logs too). Smoke `online-netbot-actions` (barter, craft, a trade between players, stakes, steal, PvP, drops) passes all but `a respawn` (below) |

**Seen, not fixed**: smoke `online-netbot-actions` misses `life: Tester1 comes back at`:
the server now brings a dead player back after 120 s (`it comes back in 120 s`) and the
bots run 200 s, so the respawn falls after the run; not from this batch (no branch here
touches `life`), the scenario or the server's wait for it should change. Netbots placed at
the first-join mailbox but walking their grid are pulled back every second (`from nowhere
yet: no way there`); with `NVF_NETBOT_SPOTS` near the mailbox they stand quietly. The test
folder's `server/safe-zones.txt` comment still says a line without a radius is a 500-unit
sphere (now: the reference's volume when it has one).

**Test build**: Desktop\NVForever-online-test: `nvforever.exe` and `netbot.exe` replaced
(old ones `*.old-5bb0557c0` in NVForever-online-test-backups), build-id 3c62581c8,
server.toml unchanged (no new keys); zip `NVForever-online-test-3c62581c8.zip` (74 files,
no home-*, ads_sway.ini or dlss).

### 26.158 The PvP arena: queues at a terminal, kits, the fallen on the stands (2026-12-17, online/arena-0)

The owner made MPPvPArena.esp (an interior cell `MPArena`: a pit, a gallery with benches
all round, the markers `MPArenaSpawn1`, `MPArenaSpawn2` at the pit's two ends, a door out)
and asked (2026-12-17) for it to work through the server's Lua: a terminal where a player
queues for a fight of 1x1, 2x2 or "3x2" (taken as 3x3, asked of the owner); a full queue
starts the fight; before it a window to pick a kit (energy weapons, unarmed, melee, guns);
whoever dies in the arena in this mode comes back at once on the arena's top rows.

**The script** (`tools/online/scripts/arena`, rewritten): the queues (a player in one at a
time), one match at a time. A full queue's players (alive and in the game; teams in turn of
joining) get the kit window (`kit_seconds`, 20; a fighter who picks none gets
`default_kit`); then each is healed, moved to its team's place (`team_a`, `team_b`: the
markers and two spots beside each), given its kit (kept in the store as owed) and a respawn
rule (below); hits count after `ready_seconds` (5). A fallen fighter is out (the chat says
who beat whom); the last team standing wins (`prize` caps each, its wins in the store, `/arena
top`); after `match_seconds` (300) the team with more standing wins, else a draw. Then the
rules are taken back, the kits too (what is left of them, no more than the player holds),
and everyone is on the stands. A fighter who leaves is out; what it owes is taken back at
its next log-in (and after a restart or a `lua reload`: the store keeps it). Inside the
arena only a match's opponents hurt one another (spectators cannot be hurt); outside, the
server's own PvP rules stand (`pvp_elsewhere = false`: no hit outside, the old example's
rule). Words in English or Russian (`lang`). The kits' items are FalloutNV.esm's, their
Editor IDs checked against its records [observed: a scan of the master's EDIDs].

**What the server gained for it** (the Lua API, README):

- `nvf.world.terminal(reference)`: a placed terminal (its base a TERM) whose use the
  package hears as `activate(p, reference)` in place of its own screen. The server names it
  to the players' games with the bank's terminals (`repl::Term::Remote`, `server::terminals`):
  activated, the game asks the server (`Term::Open`), which shuts the screen (page 0) and,
  within reach (`out_of_reach`, as the bank's), tells the script. No protocol change.
- `p:respawn_rule{at, wait, keep}` (permission `players.write`; `nil` takes it back): the
  player's next deaths bring it back at one of `at` in turn after `wait` seconds, without the
  starting kit; `keep`: no body is laid and nothing leaves its inventory (`server::life`:
  `Life::Body` with container 0). The rule is the server's (`life::set_rule`, by session,
  gone with the session); a death under it is held with its place until the player is back.
- A place may be a spot of a cell: `{cell = "MPArena", x, y, z, yaw}` (yaw in degrees),
  for `teleport` and the rules, where no reference marks it.

**Protocol 203**: a `Life::Body` of container 0 leaves no body, its player's game keeps what
it carries (`client::life`, the netbot too); a game of 202 would empty its own inventory, so
the version goes up. `golden-packets.txt` still reads protocol 201 (it was not rewritten at
202 either): the batch rewrites it (`NVF_GOLDEN_WRITE=1`).

**Open**: the plugin has no terminal and no marker on the stands. The terminal is named
`MPArenaTerminal` in package.toml (a terminal reference the owner places in the GECK with
that Editor ID; until then `/arena` inside the arena opens the queues). The stands are eight
spots behind the gallery's benches worked out from the plugin's layout (the gallery's floor
pieces at z 2688, the benches' rows) [hypothesis: not walked in a game]; XMarkerHeading
references named in `stands` replace them. A kit is given, not equipped (the server cannot
equip a player's item on its game). Checked: clippy only (batch rule); the live check (two
netbots or clients queue 1x1, a death on the stands, the kits back) is the batch's.

### 26.159 Batch 17: the PvP arena (2026-12-17, online/batch-17)

online/batch-17 = p1-server e761b2962 (26.157) + online/arena-0 (26.158), merged without a
conflict, then two commits of the batch's own: `golden-packets.txt` rewritten for protocol
203 (`NVF_GOLDEN_WRITE=1`, the one test run), and a fix the live check found.

**Fixed: a script window's line counted from 0.** The game sends the picked line of a
window's list counted from 0 (`nvf_play::script_window`), and nvf-lua passed it on as is,
while scripts index their lists from 1 as Lua does. The arena's menu so answered "pick a
line first" for the first queue (1x1), joined 1x1 from the 2x2 line, and gave the kit one
line down (the Guns line gave none: the default). nvf-lua now adds 1 at the boundary
(`selected` is `list[selected]`; README and nvf.d.luau say so); its window test picks the
second line and reads 2. No other script used `selected`.

**Live check** (one --release build, server with the owner's server.toml copy plus
MPPvPArena.esp, two windowed clients with the agent bridge, admins): `/arena` opens the
menu (an admin anywhere, anyone inside the arena); both join 1x1, the match is announced,
each picks a kit in the window (Guns and Energy weapons after the fix: the right items,
logged as `arena kit`), both are moved to MPArenaSpawn1 and 2 (-18196, -6256 / -4116) and
told "Fight!" after 5 s. A laser rifle's hits on the other player count (20.3 each, 200 HP
to 0); the beaten one comes back by the arena's rule at a stands spot 3 s after it died,
keeping what it held, no body; the winner gets 50 caps; the kits are taken back from both
(only what is left). `/arena stop` (admin) calls a running match off and takes the kits
back. The stands spots are on the gallery above the pit (seen in a screenshot from
-17700, -3860, 2673) [observed]. Ten netbots of protocol 203 join and log in.

Seen, not fixed (small): the kit window's longest line (Energy weapons, its items) runs past
the window's right edge at 1280x720; the chat shows "Arena: Arena 1x1: ..." (the sender's
name and the line both say Arena). Still open from 26.158: no MPArenaTerminal in the plugin
(the server warns `no reference "MPArenaTerminal"`), kits are given, not equipped.

Test build: Desktop\NVForever-online-test (nvforever, netbot, nvf-mcp replaced, the old
ones as *.old-3c62581c8 in NVForever-online-test-backups; scripts\ replaced by the
branch's, the old folder kept there as scripts.before-0196546b1; server.toml untouched: it
already lists MPPvPArena.esp), zip NVForever-online-test-0196546b1.zip.

### 26.160 The arena's kit put on at once; the plugin's terminal and stands (2026-12-17, online/arena-1)

The owner placed in MPPvPArena.esp the terminal `MPArenaTerminal` (the name package.toml
already used) and three markers on the stands, `MPTribuneSpawn1`-`3` (XMarkerHeading, the
east gallery, z 2672-2685) [observed: the plugin's records], and asked (2026-12-17) that a
match's weapon and armour be put on at once. `stands` now names the three markers in place
of the eight guessed spots.

A kit's item with `equip = true` (each kit's first weapon and its leather armour) is put on
when the match starts: the script's new `p:equip(item)` (permission `items`) has the server
send the player's game `repl::Effect::Equip { items }` (code 18, an item of its own); the
game keeps each until the player holds it (the give comes by its own way, perhaps a frame
later; [`EQUIP_WAIT`] frames at most) and puts it on as the console's `player.EquipItem`
(`client::standing::equip_client`), so the worn state reaches the server as the player's
own equipping does. **Protocol 204**; `golden-packets.txt` gains the new sample and is
rewritten by the batch (`NVF_GOLDEN_WRITE=1`). Checked: clippy only (batch rule).

### 26.161 Containers in the world filled by loot presets: the owner's trail caches (2026-12-17, online/world-loot-0)

The owner put containers along the trails in their plugin `trails.esp`, Editor IDs beginning
`MPtrailscontainer`, and asked for their loot (2026-12-17). Loot presets (§26.33) filled
only an event dungeon's containers and merchants' goods; now a preset can name placed
containers itself:

- `loot.toml`: a preset's new key `containers = ['<Editor ID beginning>', ...]`. Every
  placed container (`REFR` of a `CONT`) whose Editor ID, or its base's, begins with one of
  them, any case, is that preset's (by Editor ID, never by FormID, so a plugin's new
  containers need no number). A container two presets name takes the first.
- `world_loot` (server, every 5 s, after the kept containers are put on the world, like
  the merchants' restock): a container still as its plugin made it (no contents of its own
  in the server's world: never filled, or made anew since) is emptied and given a roll of
  its preset (`loot::give`, leveled lists rolled as AddItem does). That is at the server's
  start and again whenever the world respawn (§26.28, `[respawn] container-hours`, 72
  game hours by default) or the original's cell reset makes it anew. A container a player
  took from keeps what is left until then.
- The bases of the containers found are made to respawn for the run
  (`World::set_container_respawns`, as SetContainerRespawns), whatever the plugin's
  Respawns flag, so a container a player changed starts its clock (`stash`). [design]
  A vanilla base named only through a reference's Editor ID would make the base's other
  references respawn too; the owner's containers are matched by name, so name the base.
- Each fill is one database operation (`loot`, the container's rows as they are, §26.45):
  a restart neither loses nor rolls it again.
- Template: `tools/online/loot.toml`'s `[trails]` (`containers = ['MPtrailscontainer']`,
  2-4 draws: caps, common ammunition, Stimpaks, RadAway, Rad-X, Med-X, rarely a Stealth Boy
  or a Super Stimpak); its numbers are a start for the owner to change. The server needs
  `loot = 'server/loot.toml'` in server.toml (empty by default) and `trails.esp` in its
  load order.
- Log: `world loot: [trails]: N containers (...)` once, a warning when a preset's names
  match nothing, and one `world loot: <container> <ref> (<cell>) from [trails]: ...` line a
  fill. No protocol or schema change; server only.

Checked: clippy (`-p nvforever`), unit tests of the key and the name match written (not run,
batch testing). Not checked live: waits for a batch (a server with trails.esp loaded, a
container opened, `respawn now <ref>` then the refill).

### 26.162 Batch 18: the arena's terminal and kit, the trail caches (2026-12-17, online/batch-18)

online/batch-18 = online/batch-17 (26.159, not yet in p1-server) + online/arena-1 (26.160,
a fast-forward: it was made on batch-17) + online/world-loot-0 (26.161, made on p1-server
e761b2962). The one conflict was the section number: both branches wrote 26.160, so
world-loot's became 26.161 (its code comments and loot.toml's too). Then one commit of the
batch's own: `golden-packets.txt` rewritten for protocol 204 (`NVF_GOLDEN_WRITE=1`, the
test passes). **Protocol 204**, schema unchanged (16). Nothing else was fixed.

**Live check** (one --release build, server with the owner's server.toml copy, its
`loot = 'server/loot.toml'` plus the `[trails]` preset, the owner's latest trails.esp and
MPPvPArena.esp; two windowed clients with the agent bridge):

- Arena: the server finds `MPArenaTerminal` (0x12000C9C); `tp <player> MPArenaTerminal`,
  then activating it opens the arena's window (1x1, 2x2, 3x3 with their counts). Both
  players join 1x1, the match is announced, the kit window opens; with no pick in 20 s both
  get Guns, are moved to MPArenaSpawn1 and 2 and told "Fight!", and each holds the hunting
  shotgun and wears the leather armour already (inventory: equipped; the HUD shows the
  weapon's condition and ammunition) [observed]. Shotgun hits take the other from 200 HP to
  0; the beaten one stands on the east gallery (-16969, -5150, 2673) 3 s later, the winner
  is moved there too after the match, the kits are taken back from both, 50 caps to the
  winner.
- Trail caches: at the start `world loot: [trails]: 38 containers (MPtrailscontainer)`, all
  in goodspringstrail, each with its roll logged. One opened (0x0D000D08) held the logged
  Stealth Boy and Stimpak; taken, the server started its clock (`respawn: ... was changed`);
  `respawn now 0x0D000D08` put it back and world_loot gave it a new roll (2 Stimpaks,
  5.56mm, 20 gauge, a Super Stimpak), which the opened box showed.
- Ten netbots (`bots 10 150`) with both players on: 12 players, 30 fps, frame 33.6 ms, work
  8.5-9.8 ms, memory 1548 MB steady; no panic or error. `stop` ended the server cleanly.

Seen, not explained: both clients vanished at once (19:40:25-27) with no line in their logs
and no crash report, the server untouched; started again the same way (nohup) they ran
through the netbot test. The likeliest cause is the shell that had started them, not the
game [hypothesis]. Still seen from 26.159: the kit window's Energy line runs past its right
edge at 1280x720. Not checked: a kit picked by click (the bridge's clicks on the window's
rows did not take this time), 2x2/3x3, a container's 72-hour respawn by the clock.

Test build: Desktop\NVForever-online-test (nvforever, netbot, nvf-mcp replaced, the old ones
as *.old-0196546b1 in NVForever-online-test-backups; scripts\ replaced, the old folder kept
there as scripts.before-06e03d00a; server\loot.toml gains the `[trails]` preset, the old
file kept as loot.toml.before-06e03d00a; server.toml untouched: it already has `loot` and
trails.esp), build-id 06e03d00a, zip NVForever-online-test-06e03d00a.zip (74 files, no
home-*, ads_sway.ini or dlss).

### 26.163 The settings page online: the server's rules, hidden rows, the console an admin's (2026-12-17, online/online-settings-0)

The owner (2026-12-16): the settings page holds a great many tweaks and settings an online
game does not need; order them and choose the ones that are the same for everyone. The
proposal (918 rows sorted, Claude Doc of 2026-12-16) and the owner's answers of 2026-12-17:
the server's rules are the original's unless its `server.toml` names them; NVF Features'
movement (`sprint`, `advanced-movement`, `advanced-recoil`, `weapon-handling`,
`movement-inertia`) on for everyone; aim assist removed; no companions online (their rows
hidden); the console removed for players.

Before [observed, code read at 0baac680c]: the page knew nothing of online play. Each
player's game took every tweak from its own `NVForever.ini` (Weightless, Action Points per
second running, Pick Any Lock…), except the level-up's rules, which `Tweaks::for_online`
set to the original's in every game.

- **Which row is which** (`crates/nvf-settings-layout/src/online.rs`, shared with the
  launcher): `SERVER`, 230 rows, the server's rules (experience and level-ups, movement and
  AP, weight, damage, criticals, explosives, locks, hacking and stealing, trade and repair,
  fast travel, NPC rules, `physics-rate`, NVF Features' movement and world rows);
  `HIDDEN`, 101 rows an online game has no use for or does not allow (saves and their keys,
  waiting, sleeping and the pause, the difficulty, kill cameras, companions and revive,
  god mode tweaks, `hardcore` and `tweak-xp-multiplier` (the server's own `hardcore` and
  `xp-multiplier` decide), aim assist, the console and its rows, Code Mods, `sky-clock`);
  `ADMIN_TABS`, the Debug tab; every other row the player's own. A test keeps each listed
  key on the page and in one list only.
- **The server** (`server.toml` `[settings]`, `server_config`): a rule's key as
  `NVForever.ini` names it and its value (`tweak-run-ap-cost = 0.5`); a key that is not a
  rule ends the start with an error saying so. The server's own game takes them
  (`online::take_server_settings`), and each player is told them once its stream starts
  (`standing`: `repl::Effect::SettingsFrom { count }`, then one `repl::Effect::Setting { key,
  value }` each). Protocol 205.
- **A player's game** (`nvf_play::online::settings`): while it plays on a server, every
  rule takes the server's value (the one named, else `SERVER_DEFAULTS`, else the row's state
  before the INI was read: the original's), every hidden row the original's (`aim-assist`
  off, `HIDDEN_FORCED`). The player's own values stay in its INI (`settings::KeptRows`: a
  write of the INI meanwhile keeps them) and come back when it leaves the server. The page
  greys a rule ("Set by the server"), hides a hidden row and, to a player who is not an
  admin, the Debug rows; Defaults leaves them. The console does not open for a player who is
  not an admin (one the server told its modes, `Effect::Admin`).
- `Tweaks::for_online` now keeps only the XP multiplier the server's: the level-up's rules
  are the server's through the page in every game, so a server that names
  `tweak-perks-per-level` gives the same level-up in its own game and in each player's.

Not done: the Debug tab's name stays on a player's rail (its rows hidden); a value that is
not one of a row's is only logged by the game that takes it, not refused at the server's
start; an admin whose rights are taken away keeps the console until it rejoins. The server
does not check the rules a player's game plays by (a changed game can ignore them): its own
checks (speed, locks, weight) are separate work.

Live check for the batch: a server with `[settings]` `tweak-run-ap-cost = 0.5`; a player
whose own INI has Weightless and `tweak-run-ap-cost = 0` joins: its log says the word taken
(`online settings: the server's word taken: 230 rule(s), …`), running costs AP, its INI
still holds its own values after a change of another row, the page greys the rules, hides
the Saving category and Aim Assist, ` does not open the console; an admin's does; back at
the main menu its own values return.

### 26.164 Who may send each message: one row per kind (2026-12-17, online/net-rules-0)

The owner's "flags" (design doc "Флаги replication", after FOnline's property flags),
step 1. The server's gate (`online/server/gate.rs`, §26.1) already held every message a
player sends to its log-in phase, a rate and a size; what it did not say is *which side*
sends a kind. That lived in two hand lists in the link (`Progress::host_only`,
`Progress::passed_on`, the same list twice) and nowhere for the reliable items: a
player's item of the server's own kinds (world changes, a notice) went through the gate
under one shared row ("reliable item") and only no system taking it kept it harmless.

- `nvf-net/src/rules.rs`: `Side` (Server, Client, Both), `Relay` (None, Others) and a
  row (`Flow`: name, from, relay) for every kind of `Progress` (an exhaustive `match`: a
  new kind does not build without its row) and every reliable item kind (a test fails for
  a kind number with no row). `host_only` and `passed_on` read it. No client kind is
  passed on today (`passed_on` was false for every kind a client may send already; the
  link's code for it stays, for a kind that sets `Relay::Others`).
- The link drops a player's message of a kind only the server sends (the Msg kinds a host
  never takes: Welcome, Clock, Npcs, ...; a host-only `Progress`) as before, and now counts
  it: `GuardCounts::wrong_way` and its last kind, logged by the gate's `guard:` line
  ("N message(s) of a kind only the server sends dropped (last: clock)"). A stray packet
  of no known player is not counted.
- The gate gives each reliable kind its own row, named as `rules::item` names it: game
  master, terminal, script window, party, house and faction had the one shared row (same
  numbers, a bucket each now). World changes and notices are `Class::ServerOnly` and an
  item of no kind `Class::Unknown`: dropped in any phase ("only the server sends it",
  "no such kind"), before their rate counts.

Not in this step (the doc's steps 2-4): who may see or set each field of a player's state
(the next branch), role (admin) in the table (still `gm.rs`/`admin.rs`), rate numbers in
server.toml, and kicking a player for such messages (the owner chose: log first).

Checked: `cargo test -p nvf-net` (114, new: `a_players_server_only_messages_are_dropped_and_counted`
with a forged client's KillCredit and Clock; the three `rules` tests); clippy of nvf-net
and nvforever clean. The gate's new test (`each_reliable_kind_has_its_rules_row`) is
written but not run: the nvforever test binary does not link in the cloud. No build, no
live check (batch).

### 26.165 The others see a player's health and gear by the server's word (2026-12-17, online/state-word-0)

Step 2 of the owner's "flags" (on top of 26.164). The link passed a player's state to the
others the moment it came, as its game wrote it, the cloak (§26.37) its one field set by
the server: the bar over a player's head was its own game's number, and its worn armour
and weapon in hand whatever it named. The server only logged a worn item its stand-in did
not hold (`characters`, "wears ..., which its stand-in does not hold") and answered a
health that parted from the stand-in's twice in a row with its own, to that player alone.

- `nvf_net::rules::STATE_FIELDS`: every field of `PlayerState` with its source: `Server`
  (health, `more`: the cloak), `Checked` by the server's movement check (place, feet, yaw),
  by what the stand-in holds (weapon, its mods and ammunition, worn), by the weapon's pace
  (flags, attacks, reloads) or reach (furniture), or `Cosmetic` (pitch, emote, Pip-Boy).
  A test destructures the struct field by field, so a new field fails it until it has its
  row.
- `ServerWord { health, denied }` and `Session::set_server_word` (by slot): the link puts
  it on each state before relaying it (health replaced; a denied item taken out of the worn
  list, a denied weapon cleared with its mods and ammunition) and keeps that for the
  repeats to newcomers; the game's `Event::State` is still the state as sent (the
  holdings check compares it with the stand-in).
- The server (`stand_ins`, beside the cloak) makes the word every frame for each player
  with a stand-in: health in percent from the stand-in (`health_now_and_full`), and the
  weapon and worn items of its newest state that are playable items its stand-in holds
  none of (`characters::held_by` = 0; Fists, non-playable and unknown forms never denied).
  An item new in a state is judged by the next frame, so a race (picked up and put on at
  once) shows it a frame late at worst. When a player's denied list changes to a non-empty
  one: `state: player N's state names 0x... its stand-in does not hold: the others do not
  see it`.

No protocol or schema change. The players' own screens are untouched (their own health
and gear stay their game's; the server corrects those as before).

Checked: `cargo test -p nvf-net` 117 pass (new: `the_others_hear_a_state_with_the_servers_word`,
`every_state_field_has_its_source`, `the_servers_word_replaces_health_and_clears_what_is_not_held`);
clippy nvf-net + nvforever clean. No build, no live check (batch). For the batch's live
check: two clients, one hurt (bar on the other's screen follows the server's number, the
log line on a forged worn item cannot be made without a forged client; a netbot sends no
worn items); a player picking up armour and putting it on at once (no flicker seen by the
other); a dead player's bar (§26.114); 10 netbots, frame time against the base.
Risk: if a stand-in's full health parts from the player's (seen once: 260 against 200,
batch 14), the others' bar shows the stand-in's percent.

### 26.166 The server's folder in order: no text lists, each file in its folder (2026-12-17, online/server-tidy-0)

The owner (2026-12-17): the server's `.txt` files out and its TOML in order, each thing in a
folder and a file of its own.

- **The lists are TOML** (`engine/nvforever/src/server_lists.rs`): `keep-quests` and
  `personal-quests` (`quests = [...]`), `spawn-points` and `first-join` (`points = [{ place,
  name }]`), `start-kit` (`items = [{ form, count }]`), `safe-zones` (`zones = [{ cell |
  place, radius, name }]`). A `.toml` is read as TOML, anything else as the older text file
  (one a line, `#` comments), so a server or a smoke fixture with `.txt` still runs. A key or
  field not named, a count of 0, a form of two words, a cell with a radius is an error naming
  the file and the entry [engineering choice]. Both give the readers (`online::life`,
  `online::zones`, the quest gate) the same lines, so their rules did not change.
- **The folder**: `server\server.toml` beside nvf-server.exe, and by subject beside it
  `quests\`, `players\`, `world\` (safe zones, events), `economy\` (loot, vendors), `housing\`
  (houses, building), `lang\`, `scripts\`, `examples\` (every file as it ships). The
  templates in the repository are laid out the same (`tools/online/server/`).
- **nvf-server.exe** takes `server\server.toml` when it is there, else the older
  `server.toml` beside it; the server's home (`home-server`) is now beside the exe, not beside
  the settings file, so it stays where it is. The server's `lang` is `lang\` beside a
  `server\server.toml`, `server\lang\` beside an older top-level one (whose `lang\` is the
  game's own words).
- **The bank's, the parties' and the factions' settings in files of their own** (the owner,
  same day: "давай в отдельные"): `[bank]`, `[party]` and `[faction]` of server.toml may hold
  only `file = '<path>'` (`economy/bank.toml`, `players/party.toml`,
  `players/factions.toml` in the template), whose keys, at the file's top with no table,
  are then that section's (`server_config::own_keys`). The keys in server.toml itself still
  work; both at once, or a table in the file, is an error naming the section.
- **Handed out**: `server/server.toml` and `server/server.ini*` are kept out of the build the
  server gives players, as the top-level ones were.
- Left at the top of a test build on purpose: `build-id.txt` (the launcher's build id) and
  `THIRD-PARTY-LICENSES.txt`. The test folder moves to the new layout in the batch that
  carries this (its server.toml values kept, only the paths changed; `sample-daily\` goes,
  its plugin already lies in home-server\mods; the netbot scripts and the masters report go
  to `tools\`).
- Checked: clippy (nvforever, nvf-server); the new module's and the templates' tests are
  for the batch's test run.

### 26.167 Batch 19: the settings page's rules, who sends what, the others by the server's word, the server's folder (2026-12-18, online/batch-19)

online/batch-19 = online/p1-server 0baac680c + online/online-settings-0 (26.163) +
online/state-word-0 (26.165, with net-rules-0 under it, 26.164) + online/server-tidy-0
dbc814bca (both its commits; it had written 26.163 too, so it became **26.166**, with its
code comments, the template's header and the server window's). Conflicts: only the doc
(both sections kept) and `server_config.rs`'s module comment (both lines kept). One commit
of the batch's own: `golden-packets.txt` rewritten for protocol 205 (`NVF_GOLDEN_WRITE=1`;
`cargo test -p nvf-net` 117 pass). **Protocol 205** (only online-settings raised it), schema
unchanged (16). `python tools/smoke verify` fine; clippy -D warnings clean (nvf-net, nvf-play,
nvforever, nvf-lua; fnv-game, nvf-settings-layout, nvf-server). Nothing else was fixed.

**Tests run**: nvforever's gate test `each_reliable_kind_has_its_rules_row` (26.164: it had
not run in the cloud) passes, with the gate's other tests, `server_lists` and `server_config`
(the templates read) - 34 pass.

**Live check** (one --release build; the server with a copy of the owner's server.toml in the
new layout, `[settings] tweak-run-ap-cost = 0.5`, Tester1 an admin, Tester2 not; two windowed
clients with the agent bridge):

- Server's folder (26.166): the log says `settings from ...\server\server.toml`, `lang: en/ru:
  171 texts from ...\server\lang`, the bank, parties and factions with the owner's values
  read from their own files, `1 personal quests named in ...\quests\personal-quests.toml`,
  `120 kept by the list`, `6 spawn points (4 of plugins, 2 listed), 1 first-join points, a
  starting kit of 5 stacks`, the three Lua packages from `server\scripts`. nvf-server.exe
  with no argument started the server with `server\server.toml` beside it and made its home
  beside the exe. The owner's real test-folder config (after the move) loaded the same way.
- Settings page (26.163): each client logs `online settings: the server's word taken: 221
  rule(s), 79 hidden row(s)` with `tweak-run-ap-cost 0.5` and `aim-assist 0`; the page greys
  the rules with "Greyed out: Set by the server" (Action Points per Second Running shows the
  server's 10, i.e. 0.5 of 20); Tester2's Debug tab is empty ("No settings here.") and its `
  does not open the console (`console: not opened: on this server only an admin opens it`);
  the admin's Debug tab has its five rows and its console opens. Tester2's NVForever.ini kept
  its own `tweak-run-ap-cost=0.00`, `tweak-weightless-armor=1`, `aim-assist=1`.
- The others by the server's word (26.165): Tester2's leather armour, put on after the start,
  is seen on Tester2 from Tester1's screen; a shotgun hit (196 of 200) shows a near-full bar
  over Tester2's name tag on Tester1's screen. More hits were refused by the arena's script
  (`Here only the fighters of a match hurt one another`), so a deeper wound was not seen.
- Nine netbots (`bots 10`; NetBot1's log-in was refused by this kit's old account of that
  name, not by the batch) with both players: 11 players, 30 fps, frame 33.6 ms, work 9-10 ms;
  no panic, no `wrong way` drop.

Seen, not explained: each client logs the server's word twice at the log-in, first "0 rule(s)
named, admin no", then after the stream starts again "1 rule(s) named" with the right admin
flag; the first lasts under a second. Not checked: running AP drained at 0.5 in play, the
Debug tab's name still on a non-admin's rail (26.163 says so), a dead player's bar, the
forged worn-item log line (needs a forged client).

Test build: Desktop\NVForever-online-test in the new layout: `server\server.toml` with the
owner's values (only the paths new, `[settings]` as the template's comment, `[bank]`,
`[party]`, `[faction]` moved to `economy\bank.toml`, `players\party.toml`,
`players\factions.toml`), its lists as TOML (start kit with Stimpak 100, personal quest
OnlineDaily), events/loot/vendors/housing/building as they were, `server\lang\` kept,
`scripts\` moved to `server\scripts\`, `examples\` the new templates; `sample-daily\` and the
top-level server.toml gone; `netbot-*.txt` and `masters-report.*` in `tools\` (the .cmd
calls `..\fnvtool.exe`); start-server*.cmd point at `server\server.toml` without the copy
line. nvforever, netbot, nvf-server, fnvtool replaced. Everything old in
NVForever-online-test-backups\batch-19\ (`*.old-06e03d00a`). build-id 47d44a8f7, zip
NVForever-online-test-47d44a8f7.zip (85 files, no home-*, ads_sway.ini or dlss).

### 26.168 A Discord bot showing who is online (2026-12-18, online/discord-bot-0)

The owner (2026-12-18): "надо бы какого дискорд ботика сделать который онлайн показывает".

- **The server's public status** (`online::content_http`, `admin::public_status`): the
  server's HTTP port (the game's port + 1, 47961 by default) answers `GET /status` for
  anyone with JSON: `online`, `max_players`, `players` (names), `uptime`, `hour`, `days`.
  Only a player whose session is `playing` is listed, never a hidden admin (`/hide`,
  §26.152); nothing else of `NVF-STATUS` (places, traffic, roles, memory) goes out
  [engineering choice]. The admin's status step sets it each second; 503 before the first.
  `Access-Control-Allow-Origin: *`, so the landing page may show the count too.
- **nvf-discord.exe** (`crates/nvf-discord`, root workspace; ureq + toml + serde_json, no
  new crate): reads `server\discord.toml` (template `tools/online/server/discord.toml`),
  fetches the status every `every` s (60, 15 at least) and keeps **one message** in a
  channel: green embed with the count of the cap, the names (cut at 1000 characters with
  "and N more"; Markdown escaped, mentions off), the address players type, the game's clock
  and the uptime; red "server offline" after two failed fetches in a row. The message's id
  is kept in `server\discord-message.txt`, so a restart edits the same message; a message
  deleted by hand is posted again. Words in `ru` (default), `uk` or `en`.
- **Two ways to Discord**, REST only (no gateway, so no "Playing ..." presence line): a
  **bot** (`token` or `NVF_DISCORD_TOKEN`, `channel` id; optional `counter-channel`, a voice
  channel renamed "🟢 Онлайн: 3/40", at most once in 5 min 10 s since Discord allows two
  renames in ten minutes), or a **webhook** URL (`webhook` or `NVF_DISCORD_WEBHOOK`), no bot
  at all. A 429 waits Discord's `retry_after`; 401/403/404 are told with what to fix.
- **Never handed out**: `discord.toml` (it may hold the token), at the top or in `server/`,
  is kept out of the test build the server lists for the launcher (`build_keeps_out`).
- `--print` shows the message for the status now and sends nothing; `--once` updates once.
- Checked: clippy -D warnings (nvf-discord, nvforever); `cargo test -p nvf-discord` 6 pass;
  `public_status` and `build_keeps_out` tests are for the batch's test run. Not yet seen in
  a real Discord channel (needs the owner's bot or webhook).

### 26.169 A new build put on the server from the owner's computer (2026-12-18, online/server-publish-0)

The owner (2026-12-18): "надо еще придумать как обновлять удаленный сервер" (the rented
Windows server, reached only by RDP). Of three ways (a push from the owner's computer; a zip
and a script over RDP; the server fetching a GitHub release), the owner chose the push. The
server's folder is already the build its players' online launchers fetch (§26.18), so putting
a build on the server updates the players too.

- **nvfo-publish.exe** (crates/nvf-online-launcher, a console program beside the launcher):
  run in the owner's test build folder. It reads the server's address and its key from
  `nvfo-publish.ini` beside it (written empty the first time; `nvfo-publish <address> <key>`
  takes them from the command line, `--no-wait` for scripts), lists and hashes the folder as
  the server lists its own build, asks the server for its list (`GET /build/manifest`; none:
  every file goes) and sends only the files whose hash the server lacks, then the whole list.
  The ini, with its key, is never sent nor handed out.
- **The server** (`online::server::update`, on its HTTP port): off unless server.toml sets
  `update-key` (12 characters at least; never written to the log). `PUT
  /update/files/<sha256>` takes one file into `update\blobs\`, kept only when its SHA-256
  is that one; `POST /update/apply` takes the new list and works out the plan: a file with
  the same path and hash stays, any other must have been sent or be one of the old build's
  (copied), a file of the old build the new one does not list goes, and **a file under
  `server\` the server already has is never replaced** (its owner's settings; a new one is
  added). A wrong key waits 2 s and is refused (403). The plan is `update\ready.txt`.
- **The countdown**: the players are told (`update.soon-min` / `update.soon-sec` in
  `server/lang`, each in their language) at `update-warn-seconds` (300) and at 2 min, 1 min,
  30 s and 10 s; with nobody on it restarts at once. Then it is `restart` (§26.51): the world
  kept, the players told to wait, exit code 75. Console `update` (what waits), `update now`,
  `update cancel` (players told `update.cancelled`; the files sent stay for the next one).
- **The server window** (crates/nvf-server/src/update.rs), before it starts the server:
  with `update\ready.txt` there, it copies the database (`home-server\server.sqlite3*`) into
  `backups\<UTC time>-<old build>\`, moves each file the plan replaces or removes into its
  `files\` and the new ones into place (the window's own exe can be moved while it runs: the
  new one is used the next time it opens, the window says so). A failed step puts back what
  was done. The last 5 backups are kept.
- **Rollback by itself**: when the new build ends by itself before its first status line, or
  sends none in 300 s, the window stops it, moves the new files into the backup's `failed\`,
  puts the old files and the database back, and starts the old build.
- `update\` and `backups\` are never handed out to players nor taken by a publish
  (`build_keeps_out`, the launcher's `is_players_own`).
- `discord.toml` (the bot's token, 26.168) and `discord-message.txt` stay home as well:
  nvfo-publish leaves them out as the server's list does (batch 20).
- Batch 20's live check changed the window: it looks after the server in `App::logic`, which
  runs while it is minimized too; a build whose program does not start, that ends later than
  its first moment, or that hangs is undone (26.170).
- Checked in batch 20 (26.170). On the rented server: the first build with this has to be put
  there by hand, with `update-key` in its server\server.toml.

### 26.170 Batch 20: the Discord bot, a build put on the server from afar (2026-12-18, online/batch-20)

online/batch-20 = online/p1-server e406c9315 + online/discord-bot-0 2c9cb134b (26.168) +
online/server-publish-0 8aefb914e (it had written 26.168 too: **26.169** now, with its code
comments). Conflicts: the doc, `online/content_http.rs` (`GET /status` and `/update/` both
stay) and `build_keeps_out` (both lists). **Protocol 205, schema 16**, unchanged.

**Fixed on the way** (all three in 26.169's work, found by the merge and the live check):

- nvfo-publish did not know `discord.toml`: it would have sent the bot's token, and the
  server, whose list never holds that path, would have refused the whole build.
- The server window did its work in `App::ui`, which eframe does not call for a minimized
  window: a server that quit for an update **or a plain `restart`** (26.51, so in every build
  before this one) stayed down until someone opened the window. It is in `App::logic` now.
- The rollback only came when the new build ended within the window's first poll (a tuple in
  an `if let` took the trial whether it had failed or not), and never when Windows could not
  start its program. Both are undone now, and the trial's time counts from its own start.

**Checks**: clippy -D warnings clean (nvf-server, nvf-online-launcher, nvf-discord,
nvforever); tests: those three crates 17 pass, nvforever's `online::server::update`,
`content_http`, `admin`, `server_config` 21 pass; `python tools/smoke verify` fine. `cargo
deny` fails on `advisories` in both workspaces, for dependencies the batch did not change:
yanked serde, serde_core, serde_derive 1.0.229 and pin-project-lite 0.2.17, and in engine
**RUSTSEC-2026-0626** in snow 0.10.0 (nvf-net's handshake; fixed in 0.10.2). Left for a
change of its own.

**Live check** (a copy of the server's folder, two windowed clients, the window minimized):

- `GET /status`: the players in the game by name; an admin gone after `/hide`, back after a
  second one. nvf-discord: `--print` shows the message, with no server the red one; with no
  token, or no settings file, one line saying so and exit code 1. Discord itself not tried.
- A wrong key: refused after 2 s, nothing written. A build of 247 MB (nvforever.exe,
  nvf-server.exe, build-id.txt, a new file under `server/`): sent in under 20 s on the same
  machine; both clients shown the countdown at 30 s and 10 s; the server back with the new
  build 10 s after it quit, both clients let back in by themselves; the changed
  `server/lang/en.toml` not taken, the new file taken, a file the new build lacks moved to the
  backup; the online launcher fetches the new build. `update cancel`: no restart, and the same
  build goes through the next time.
- Rollback: a program that ends at once, a file that is no program (back in 10 s), one that
  ends after 6 s (16 s), one that hangs (311 s): each time the old build and its database were
  back by themselves. Only five backups are kept.
- Ten netbots for 3 min: 30 fps, frame 33.6 ms, no panic.
- Not checked: Discord with a real token; the rented server over the internet; a slow or cut
  connection during a publish; the window in a disconnected RDP session.

**Seen, not changed**: the key and the files go over plain HTTP; everything of the folder goes
to the server and so to its players, the `dlss` folder's NVIDIA DLLs too when it is there;
nvf-discord started by a double click with no settings closes before its line can be read.

**Test build**: NVForever-online-test, build-id 5c08b6ec6 (nvforever.exe built at 0e487a857,
whose engine is the same); the old files in NVForever-online-test-backups\batch-20\.

### 26.171 The Discord bot shows the online count in its own status line (2026-12-18, online/discord-presence-0)

The owner (2026-12-18), after 26.168: "я вообще хотел бота который просто себе в статус пишет
сколько игроков онлайн". So the bot's own status line is now what it shows by default.

- **`mode`** in `discord.toml`: `status` (the default: the bot's status line only), `message`
  (the message of 26.168), `both`. The counter channel works in any mode with a token.
- **The status line** (`crates/nvf-discord/src/gateway.rs`): a WebSocket to Discord's gateway
  (v10, JSON) on a thread of its own: Hello → identify with no intents and the status already
  in it → heartbeats at Discord's interval (the first one jittered) → op 3 whenever the text
  changes; op 7, op 9, a missing heartbeat ack or a dropped link connect again (5 s, doubling
  to 5 min; back to 5 s after a link that lasted two minutes); close 4004 (wrong token) waits
  5 min [documented: Discord's developer documentation, gateway and its close codes]. No
  resume: each connection identifies anew, at most once in 5 s.
- **What it reads**: "🟢 Онлайн: 3/40" with a green dot while the server answers; "🔴 Сервер
  недоступен" with the red "do not disturb" dot after two failed fetches. `activity`:
  `custom` (default: only the text), `playing` ("Играет в ..."), `watching`. Words by `lang`.
- **What the owner sets up**: a bot (Developer Portal → Bot → token) invited with the `bot`
  scope and no permissions; its token as `NVF_DISCORD_TOKEN` (or `token`). Nothing else.
- New crate: `tungstenite` 0.28 (MIT/Apache-2.0; `handshake` + `native-tls`, the same system
  TLS as ureq; 0.28, not 0.30, so its `sha1`/`rand` are the versions the workspace already has).
- `--once` keeps the status line 30 s before it ends; `--print` shows the text, sends nothing.
  Test aid `NVF_DISCORD_GATEWAY=ws://127.0.0.1:<port>`: another gateway (the tests' stand-in).
- Checked: clippy -D warnings (nvf-discord); `cargo test -p nvf-discord` 9 pass, among them a
  stand-in gateway (identify with the status, heartbeat and ack, op 3 on a change, op 7
  connects again). Not seen against Discord itself (the cloud may not reach it, and it needs
  the owner's token): the batch's live check.

### 26.172 Batch 21: the Discord bot's status line (2026-12-18, online/batch-21)

online/batch-21 = online/p1-server 377f0cc90 + online/discord-presence-0 8d5bca634 (26.171),
no conflicts. **Protocol 205, schema 16**, unchanged: only `crates/nvf-discord`, its template
and Cargo.lock differ.

**Fixed on the way** (8ec511555): once the wait between gateway connections had grown to 5 min
it never went back to 5 s, whatever 26.171 says, so after one long outage every ordinary
reconnect would have left the bot offline for 5 min. `wait_after` decides it now, with a test.

**Checks**: clippy -D warnings clean (nvf-discord, nvf-server); `cargo test -p nvf-discord` 10
pass. `cargo deny` in the root workspace: licences, bans and sources fine with tungstenite,
`advisories` still fails (as in 26.170).

**Live check** (a copy of the server's settings with an admin added, 8 netbots, one headless
client; 30 fps, no panic):

- `GET /status`: the players in the world by number and name: 10; 9 without the admin after
  `hide`, 10 again after `hide off`. Players logged in but not yet let into the world are not
  counted (netbots whose spot the server refused).
- `--print`: "🟢 Онлайн: 9/150"; with the server stopped "🔴 Сервер недоступен". `mode`
  status, message and both are read; another word, or no token, is one line saying so.
- The status line against a stand-in gateway (`NVF_DISCORD_GATEWAY`, a made-up token): the
  status in the identify, op 3 at 10, 9 and 10 players, back 5 s after op 7, and "dnd" with
  the red text after the server stopped.
- Not checked: Discord itself (no `NVF_DISCORD_TOKEN` on the machine); the message and the
  counter channel, which need it too.

**Seen, not changed**: the online launcher in the test folder fetched the rented server's older
build (47d44a8f7) over batch 20's; it will do so again until that server has the new build.

**Test build**: NVForever-online-test, build-id 8ec511555; the zip has the template as
`server\examples\discord.toml` only, so that unpacking it never replaces a filled-in
`server\discord.toml`; the old files in NVForever-online-test-backups\batch-21\.

### 26.173 The Discord bot takes a status address written without http:// (2026-12-18, online/discord-url-0)

On the rented server the owner's `discord.toml` had `status-url = "127.0.0.1:47961/status"`:
ureq takes no URL without its scheme, so each fetch failed with `http: invalid format` and the
bot's status line stayed "🔴 Server offline" [observed: the owner's log, 2026-12-18].

- `status-url` written without `http://` gets it; one with no path gets `/status`
  (`62.83.55.20:47961` → `http://62.83.55.20:47961/status`); empty is the default; another
  scheme (`ftp://`) or no address is an error naming the file, at the start.
- A `status-url` on port 47960 (the game's UDP port) is told at the start: the status is on the
  HTTP port, the game's + 1 (47961 by default). Only a word: a server with other ports may use it.
- The template says both are put in.
- Checked: clippy -D warnings (nvf-discord); `cargo test -p nvf-discord` 11 pass;
  `nvf-discord --print` with `status-url = "127.0.0.1:<port>/status"` against a stand-in status
  shows "🟢 Online: 2/40".

### 26.174 The status list and the level-up notice made easier to read (2026-12-18, online/hud-look-0)

The owner, 2026-12-18: "the status effects must look better, the icons are small and read
badly; the level-up too: the C is off centre, its box should be see-through, just an amber
frame". Client only, no protocol or schema change.

- **Status list** (`nvf_play::hud_effects`, 26.151): the picture's box 30 to 44 units, the
  rows 52 apart (36 before), the name and time in the menus' larger face (`Faces::entry`)
  instead of the small one, their capitals' ink in the middle of the row. A picture keeps
  its own shape in the box (`fit`): it was stretched to a square before, so a wide picture
  was squeezed, which is part of why it read badly [hypothesis: not seen on the owner's
  screen from here]. At most 6 rows and "+n" (8 before), so the list stands no higher than
  it did. The filled amber box with the dark picture stays, as the owner's reference of
  2026-12-16. The chat's lines follow the list's top as before (`EffectsTop`).
- **Level-up notice** (`nvf_play::levelup_notice`, 26.152): the key's square is see-through
  with an amber frame 2 units thick (26 units, 22 before), the `C` in amber. The letter was
  centred by its advances, and a lone letter's room before and after are not alike, so it
  stood to one side; it is centred by its ink now (`quick_loot::ink_span`, `ink_centred`),
  and its baseline by the capitals' height (`quick_loot::cap`). `C` and `LEVEL UP` have the
  status list's dark shadow, since nothing is filled behind them any more. The notice's
  height (28) and place are unchanged, so it stays under the XP meter's amount line.

Checked: clippy of nvf-play only (batch testing). For the batch to look at: the larger
face's size beside the 44 box, the `C` in its frame, a wide picture's shape (a chem and a
food item), the list with 7 effects ("+1").

### 26.175 The gate's table says who is an admin's and which check judges each kind (2026-12-18, online/gate-role-check-0)

The owner's "flags", after 26.164 (who sends a kind) and 26.165 (whose word a state's
field is): two more columns of the gate's table (`online/server/gate.rs`).

- **Role.** `Rule::admin`: a kind only an admin's session sends. Today that is the game
  master's row (a player's one game master message is `Gm::Spawn`). The gate drops it
  from any other session before `gm_server` hears it (`gate: player N: 1 message(s)
  dropped (game master: not an admin)`); `gm.rs` keeps its own `roles::is_admin` check as
  the second line. Seen by a player: an admin whose role is taken away while its item
  window is open gets no "Spawn refused" notice any more, the request is dropped silently.
  An admin's chat commands stay with `chat.rs` (they are lines of the chat kind).
- **Check.** `check_of(event)` names, for every kind a player sends, which of the server's
  checks judges what it says and where (`reach: checks.rs`, `holds: holdings.rs`, `hit:
  hits.rs, authority.rs`, ...), and `Check::gap`: what of it is still taken on the
  player's word. The kinds of `Progress` are an exhaustive `match`, so a new kind does not
  build without its row. The table only names the checks: each is still the code of the
  system that takes the message [design: a table that *calls* them would have to carry
  every system's state]. The server logs the gaps once at its start (`gate: 7 kinds of
  message a player sends have a part taken on its word:` and a line each), and a test pins
  the list, so a new gap is added knowingly.

The gaps today (by the code, none measured live):

| Kind | Still the player's word |
|---|---|
| state, movement steps | sneaking, aiming and the attack and reload counters reach the others as sent |
| hit | a power attack and a sneak attack, partly |
| hurt | the cause (a fall, fire, a trap); the amount is bounded |
| look | its face and body (size-capped) |
| table game | a table's view and moves; the stakes go by `wager`, which is checked |
| animation | which clip its puppet plays (size-capped) |

Not done of the flags: the rates in server.toml; kicking for messages an honest game never
sends (the owner: log first).

Checked: clippy nvf-net + nvforever clean. The two new gate tests
(`a_game_masters_request_is_an_admins_alone`,
`every_kind_names_its_check_and_the_gaps_are_listed`) are written, not run: the nvforever
test binary does not link in the cloud; the batch should run `cargo test -p nvforever
gate::`. No build, no live check (batch). For the live check: the start log's gap lines;
an admin's F7 spawn still works; a forged spawn from a non-admin cannot be made without
a forged client.

### 26.176 The join's bar that stood still (2026-12-18, online/join-progress-0)

The owner, 2026-12-18: the first loading on joining, "Finding your place", "does nothing, the
bar stands at one percent all the time". Read from his client's log of that join (the rented
server, 14:49) [observed]:

| When | What was on the screen |
| --- | --- |
| 42.97 to 45.90 | Logged in; the server's kept character not here yet: the bar at "Finding your place", still for 2.9 s |
| 45.94 to 46.63 | The trip's loading screen (0.7 s) |
| 46.65 | The syncing screen down for one frame and up again: its bar back at nothing |
| 46.67 to 51.82 | The world loaded and played behind the screen; the screen waited 5.2 s |

Two causes.

- **The wait after the trip was made by the client itself.** The first join's ask for the
  server's world here (`syncing`, §26.50) went from the start, also while the log-in form was
  up: asks 1 to 3 in that log. The server answers an ask only once it holds that player in
  the place and near the feet the ask names (`SYNC_NEAR`), and before the log-in it holds no
  player at all, so none was answered. The ask that could be answered was the one after the
  trip, and it waited out `ASK_AGAIN` (5 s) from the last useless one: 3.9 s here, 2.6 s and
  1.1 s in the two joins before (the answer itself came in 0.2 to 0.3 s each time).
  Now `syncing` asks nothing and gives up on nothing while the join's own steps run
  (`Joining` not `Playing`: the log-in, the character, the trip), and an ask made before
  them does not delay the next. The first ask goes `ASK_AFTER` after the trip's loading
  screen. `join_flow` no longer takes the screen down at its end: `syncing` has it from the
  next frame, so the bar goes on from where it was.
- **A step waited for looked like a stopped program.** The bar shows steps reached
  (§26.91); within a step it only crept (9 % at most, 0.12 of what is left a second: 2.7 %
  in 3 s). Now a glow runs over the blocks not yet lit (`sync_screen::glow`: 22 blocks a
  second, a tail of 3, only the blocks' colours change, nothing is drawn again), and the
  creep is twice as fast. The wait for the character has its own words, "Getting your
  character", before "Finding your place" (the server placing it); the steps' places are in
  the order a join meets them (the start's own loading 10 %, the character 20 %, the place
  30 %, the trip 45 %, the server's world 55 %, then as before).

Not changed: the 2.9 s the server takes to hand over a kept character after the log-in (its
own work; the bar only says so now), `HOLD_AWAY` (1 s after the answer) and `ASK_AFTER`
(0.5 s). Expected after the trip: about 1.8 s instead of up to 6.5 s.

No protocol change. **Checks**: clippy -D warnings (nvf-play, nvforever) in the cloud
container; the tests of both files were changed with the code and not run (the batch's
build is the first run and the first look).

### 26.177 The server deals blackjack (2026-12-18, online/blackjack-server-0)

Branch `online/blackjack-server-0` (from `online/p1-server` e23489cf0). Protocol 206 (the
blackjack blobs of a table changed); no database or save change.

**What was wrong** [observed in the code]: a shared blackjack table belonged to the first
player who sat at it. Its game held the shoe, the dealer's cards and every seat
(`fnv_game::blackjack::shared::Shared` in `nvf_play::blackjack::SharedBlackjack`), dealt the
others from it and told them the result; the server only held each win to three chips for
one staked (`wagers::best`). A forged game could deal itself a blackjack every hand, and
deal the others at its table what it liked. §26.60 left this as "next".

**What it is now**:

- **The tables are the server's** (`online::server::blackjack`, `BlackjackTables`). The same
  `Shared` runs there, unchanged: a player who opens blackjack asks the server for a seat
  (`BlackjackAction::Sit`, with the bet limits its script opened the menu with), and is
  seated at the table of a player near it at that casino (same place, `tables::WATCH_RANGE`)
  with a seat free, else at a new table with the casino's own decks, shuffle share, payout
  and soft-17 rule (CSNO). The server does not run the table's script, so the bet limits
  of a new table are the first player's word, held to at least one chip and at most the
  casino's winnings limit [design].
- **Every game follows.** No game owns a table any more: bets and choices go to the server,
  which tells the table as it changes and once a second (`tables::blackjack_table`, an
  action from the server; a game drops the tables it has no seat at). Each seat's game plays
  its round from the seat's log exactly as it did from an owner's (`follow_shared`), so the
  felt, the chips and the sounds are as before. `SharedBlackjack` and the owner's half of
  `open`, `apply`, `follow_shared` and `close` are gone.
- **The chips are the server's count.** A bet is taken against the chips of the casino on
  the player's character on the server, not the number its game sends; a double or a split
  against what is left of them. A player banned at the casino is dealt no hand.
- **The pay is the server's round.** As a seat's round ends the server notes what its hands
  staked and bring back (`Ledger::rolls`, as the slots and the roulette wheel), and
  `wagers` gives a win at blackjack only when the stake up equals that round's and only so
  much; with no round of the server's, nothing (before: up to three times the stake).
  `wagers::best` is gone.
- **Stakes left up.** A deal waits up to 5 s while a seat's win of the round before is
  still on its way. What a seat still has up from an earlier round as the next is dealt is
  lost (its player never asked for the pay). A player who leaves, or goes, in the middle
  of a round loses what it staked there [design: the menu itself lets nobody up before the
  round is over].

- **Whose seat** (batch 22, 26.178). A server hears a table action from its sender's slot;
  the seats, and what the games are told of them, go by the public id of the session live
  in that slot. A player whose connection is lost counts as gone for the tables at once,
  though its body stands on (`offline_body`): its seat goes as a player's who gets up.

**Not yet** [design]: the dealer's hole card is in the table the games are told (a seat's
log holds it from the deal, the games draw it face down), so a forged game can read it and
play knowing it; keeping it back needs the seat's log and `Follow` to take the hole card
late. The test aid's stacked cards (`NVF_PLAY_TEST_BLACKJACK stack:`) are a table's own
and do nothing at a server's table. Poker, darts, pool, fillet and caravan are still
played by the players' games within `wagers`' limits.

**Checks**: clippy -D warnings (nvf-net, nvf-play, nvforever). New tests, not run here
(the owner's rule: no engine test runs): `server::blackjack`
`a_new_tables_limits_are_held_to_the_casinos`, `a_seats_pay_is_known_when_its_round_is_over`;
`tables` `a_shared_blackjack_table_round_trips_and_fits` takes the server's message too.
`golden-packets.txt` carries the new protocol number in its first line (no packet's bytes
changed: the blobs are the games' own).

**For the batch's live check**: a server and two clients at one casino's table: both are
seated at one table (`blackjack: <name> sits at ...`), a round is dealt when both bet
(`round N dealt to 2 seats`), each win is paid by `wagers: ... is paid N ... (blackjack`
after `blackjack: <name>'s round N ... is over: S staked, P back`; a client alone at a table;
leaving between rounds; a bet with fewer chips than the game says is not taken.

### 26.178 Batch 22: the Discord bot's address, the HUD's look, the gate's roles, the join's bar, the server's blackjack (2026-12-18, online/batch-22)

online/batch-22 = online/p1-server e23489cf0 + online/discord-url-0 f32438735 (26.173) +
online/hud-look-0 4898ae3cd (26.174) + online/gate-role-check-0 20e34be68 (26.175) +
online/join-progress-0 9d3bb9ba9 (26.176) + online/blackjack-server-0 045a5ee27 (26.177).
The only conflicts were this file's; the notes were renumbered (three branches had 26.173,
two 26.174) and the comments citing them follow. **Protocol 206, schema 16**: a server and
its players' games must be of this build together.

**Fixed on the way**:

- 508fcb481: `golden-packets.txt` had only its first line changed for protocol 206, and
  every sample carries the number in its header: `packets_are_the_recorded_bytes` failed.
  Rewritten (`NVF_GOLDEN_WRITE=1`).
- 38e741950 (blackjack): `blackjack_server` took a table action's sender, a slot on a
  server, for a public id. The second client of the live check (slot 3, public id 2) was
  never seated and its game gave up after 4 s ("the server's table is not heard"); had
  another player's public id been that slot's number, its bets would have gone to that
  player's seat. On a server long in use nearly no player's slot is its public id (a
  netbot's here was 143), so no table would have worked there.
- 311e87b4b (blackjack): a seat went only once its player's stand-in was gone, and a
  dropped player's body stands for `offline-body-seconds`: the other player sat at
  "Waiting for other players..." for 180 s [observed], with no way up. A player whose
  connection is lost is stood up at once now, its stake of the round lost.

**Checks**: clippy -D warnings clean (nvf-discord, nvf-net, nvf-play, nvforever). Tests:
nvf-discord 11, nvf-net 117, nvf-play `sync_screen`, `tables`, `blackjack`, `hud_effects`,
`levelup_notice`, `quick_loot` 46, nvforever `gate::`, `syncing::`, `blackjack::`,
`wagers::` 29; all pass. The full engine suite was not run (the owner's choice).

**Live check** (the release build; a copy of the server's settings on port 47988, two
windowed clients driven over the agent bridge, netbots; 30 fps, no panic):

- 26.173: `nvf-discord --print` with `status-url = "127.0.0.1:47989/status"` and with
  `"127.0.0.1:47989"`: "🟢 Онлайн: 3 / 150"; `"127.0.0.1:47960/status"`: the line about
  the game's own port, then the red text; `ftp://`: the error naming the file; empty: the
  default address.
- 26.174: the status list with nine effects (six rows and "+3"), the larger face, the
  pictures unstretched; `C` centred in its see-through amber frame beside LEVEL UP.
- 26.175: the seven gap lines at the start. A netbot that is no admin sends `gm 0xF 5`:
  `gate: player 3: 1 message(s) dropped (game master: not an admin)`, its caps unchanged;
  after `admin B22G1 on` the same step: `gm: B22G1 spawned 5 x Bottle Cap`. An admin's
  `/god`, `/tp` and F7 window as before; a player's `/tp` moves nobody. A game whose role
  is taken closes its window itself, so a real client sends nothing to drop.
- 26.176: a first join: "Getting your character" 19 to 23 % with the glow, the trip's
  loading screen, "Syncing with the server" 59 %, "Settling in" 85 %. From the client's
  log: playing at 03.59, the ask at 04.13, the answer 0.2 s later, "synced: the syncing
  screen comes down after 1.8 s" (5 s and more before). "Finding your place" was too short
  to catch on a local server.
- 26.177 (after the two fixes; Tester2 in slot 4 with public id 2, a netbot in slot 2):
  `Tester1 sits at Gommorah's table (1 seats)`, `Tester2 sits ... (2 seats)`, `round 1
  dealt to 2 seats`, `Tester1's round 1 ... is over: 5 staked, 5 back`, `wagers: Tester1 is
  paid 5 Gomorrah Chip for 5`, `Tester2 loses its stake of 2`; each game shows the other's
  cards and chips. A win alone at the table: `1 staked, 2 back`, `is paid 2 ... for 1`.
  Tester2's game closed in the middle of a round: `Tester2 left the table ... in the
  middle of a round: 10 staked is lost`, Tester1's round over as it stayed, Tester2 back
  with 40 chips of 50. Leaving between rounds: the seat goes, no line.
- 11 netbots and both clients (13 players): 29 to 30 fps, the frame's work 12.8 ms on
  average, 15.7 at most.

**Not checked**: a bet above the player's chips refused by the server: a player's game
never sends one (Max Bet stops at its chips: 48 of 48), so the refusal is the rule's own
test only. A banned player's bet. Discord itself (no token on the machine). The list with
exactly seven effects ("+1").

**Seen, not changed**:

- The pictures of the status list are small in their 44 box (about 40 % of it: the items'
  icons have wide empty margins), so the owner's "the icons are small" may stand; cutting
  a picture to its ink would be the next step.
- The slots and the roulette wheel on a server name a roll's player by the action's
  sender too (`SlotsPlay::player`, `RoulettePay::player`, then
  `sessions.by_public` in `server::wagers`): the same slot for public id as blackjack had
  [observed in the code, not run]. A player whose slot is not its public id would get its
  bet back from the slots instead of its win, and no roulette win.
- `NewVegasAdditions.esm` in the copied settings' list is not in the game folder of this
  machine: left out with a warning, as before.
- The grid's netbots stand in the air above uneven ground: `authority: ... move refused`
  for each, as before.

**Test build**: NVForever-online-test, build-id 311e87b4b: `nvforever.exe`, `netbot.exe`,
`nvf-mcp.exe`, `nvf-discord.exe` and `server\examples\discord.toml` replaced, the old ones
in NVForever-online-test-backups\batch-22\; the zip NVForever-online-test-311e87b4b.zip
without `home-*`, `ads_sway.ini` and `server\discord.toml`.

### 26.179 A player's window is titled by its server and character, not its number (2026-12-18, online/window-title-0)

The owner asked why a client's window said "NVForever online (player 3)". The number was the
player's number on the wire plus one: the slot the server gave this connection, the same one
the server's log and `players` print. It came from the peer model's days, when several games
on one PC were told apart by it. To a player it says nothing: it is not the character, and
the next player to connect after a leave gets the same one. (This note's number is
provisional: other branches waiting for a batch took 26.173 and 26.174 twice.)

Now (`online.rs` `player_title`, client only, no protocol change):

- joining: `NVForever Online (joining)`;
- in the world: `NVForever Online - <server's name> - <character's name>`, each part once it
  is known (the server's name comes with the server's own state; the character's name is the
  one the players list shows, the account's name until the character is loaded).

Nothing read the old title (no test aid, smoke scenario or tool matches it), so no test
launch keeps the number; the log lines still say "player N". The server's window keeps
`NVForever server (port N)`.

**Checks**: clippy -D warnings (nvforever); one unit test of the title's forms. No build and no
live check: they wait for a batch.

### 26.180 The gate's rates in server.toml (2026-12-18, online/gate-rates-0)

The owner's "flags", the rates: how often a player may send each kind of message was a
constant of the gate's table (`online/server/gate.rs`), changed only by a build.

- server.toml's `[gate]`: a key is a row's kind with `-` for its spaces (`chat`,
  `item-dropped-or-taken`, `movement-steps`; `_` may stand for `-`), its value two
  numbers, messages a second and at once: `chat = [2, 4]` (also `'2 4'`). The rate is
  above 0 and at most 10000, the burst from 1 to 10000. A kind not named keeps the
  table's numbers. An unknown key or a bad value ends the start with the error naming the
  key and the row's own numbers, as the other sections do.
- `gate::LIMITED` lists the 27 rows with a rate (a test holds it to every row a player's
  message can have); `settings_from` reads the keys, `shown` says them at the start
  (`server: the gate: chat 2/s (burst 4; the table's 4/s, 8)` or `the table's own
  rates`), and the gate takes them with its first message (`Gate::rates`). Presence, the
  server's own kinds and items of no kind have no rate and no key.
- The template (`tools/online/server/server.toml`) names every row under `[gate]` with
  the table's numbers, commented; a test holds the template to the table.

Sizes (`max_bytes`) and the log-in class stay the table's: they follow the wire's own
limits. Not done of the flags: kicking for messages an honest game never sends.

Checked: clippy nvforever clean. Tests written, not run (the nvforever test binary does
not link in the cloud): `the_settings_name_a_kinds_rate`, `a_named_rate_is_the_buckets`,
`every_row_is_sane` (now also the list against the rows), and
`the_template_reads_without_error` with `[gate]`; the batch should run `cargo test -p
nvforever gate:: server_config::`. No build, no live check (batch). For the live check:
the start line with no `[gate]` key and with one (say `chat = [1, 2]`: a third chat line
within a second is dropped and logged `chat: too often`), a typo in a key ends the start
with the list of keys. The owner's server.toml needs nothing: without `[gate]` the rates
are the table's.

### 26.181 A server's tables name their players by public id (2026-12-18, online/table-ids-0)

Branch `online/table-ids-0` (from `online/p1-server` 973544bb0). No protocol, database or
save change. The number is provisional.

**What was wrong** [observed in the code; batch 22 saw it live at the blackjack table,
§26.178]: a server hears a table's message (`net::Event::Table`) from its sender's *slot*,
and `take_events` put that number into `Tables` as it was, while every table's code, the
players' games and `wagers` name a player by its *public id* (§26.57). The two are the
same number only by chance (a fresh database: characters 1, 2 in slots 1, 2). Where they
differ:

- **The slots**: the server's roll was sent to "player <slot>" and its pay noted for the
  session of public id <slot>: the player's game never heard its roll (it spun by itself
  after its wait, and `wagers` then gave only the bet back, or another player's roll).
- **The roulette wheel**: the same for the owner's `Roll`; the others at the wheel were
  looked for by `owner == <slot>` and not found, so only their bets came back.
- **Arm wrestling** (the server's match, §26.60): the seats were the slots, so a player's
  game did not find itself in the server's view.
- The names in the server's table lines were those of other players, or "Player N".

**What it is now**: in one place, `take_events`, a server turns the sender's slot into
the public id of the session live there before `Tables` takes the message or the view
(none: dropped); `tables` gives the server's `Tables` its names by public id and drops what
it holds of a player who is gone (`leave_world` no longer takes a slot for a public id
there). `server::blackjack` takes the sender as the public id again (batch 22 had turned
it there). A player's game is unchanged: it always heard public ids.

**Checks**: clippy -D warnings (nvforever). **For the batch's live check**: two clients
whose slots are not their public ids (an old database, or join in another order than the
characters were made): the slots pay a winning line (`wagers: ... is paid` after `slots
online: rolled spin`), the roulette wheel pays both players at one wheel, arm wrestling
between them starts and ends on both screens.

### 26.182 The poison on a player's weapon is the server's (2026-12-18, online/weapon-poison-0)

**What was asked**: the owner's pick from the list of what a client still decides
(§26.177's list): "what a shot does". Read again, most of it is the server's already
[observed in the code]: line of sight, range, rate of fire, ammunition, the damage by the
server's rules, power and sneak attacks (§26.37), the critical roll. What stays the
client's is where the shot goes (spread, a miss, V.A.T.S.' chance): the server judges the
hit the client names. Moving that needs the projectile flown on the server (every shot
would wait for the server) or an aim check that refuses honest shots (the detached
camera, V.A.T.S.' lock); the owner asked not to guard that hard, so it is left.

**What was wrong**: a weapon poison. Online, the client's use of it reached the server as
any ALCH use, and the server's `Game::consume` made the player's own stand-in take the
poison [observed in the code, not run]; the poison on the weapon stayed in the client's
game and no hit the server took carried it (§26.73 said so).

**What it is now**:

- `server_holdings` (online/characters.rs): a USE of a poison (`Game::is_poison`) goes to
  `Game::use_poison_online`: it is put on the weapon the stand-in has in hand
  (`Game::online_weapon_poisons`, by stand-in and weapon, `POISON_HITS` hits) and the
  item is taken off the stand-in; with no weapon that takes one the use is refused (the
  item is given back by the usual refusal). The stand-in does not drink it.
- `remote_hit_effects` (nvf-play combat.rs): a hit of that player with that weapon on an
  actor's body adds the poison to the hit's magic items, one hit fewer left
  (`Game::take_online_poison_hit`); it works on NPCs and players alike, by the server.
- `standing_server` drops the poisons of stand-ins that left. Not kept through a server
  restart or a rejoin.

**Not done**: the client's own count of poisoned hits is its own and may differ from the
server's by a hit that the server refused; where the shot goes (above).

**Checks**: clippy `-D warnings` for fnv-game, nvf-play and nvforever. No build, test or
live check (batch). For the batch's live check: a player with a melee weapon uses a poison
(Bleak Venom), the server logs `holdings: <name>'s <weapon> poisoned with <poison>` and
the player's health does not fall; its next hits on an NPC or another player log
`combat: ... hit carries the poison ...` and the target loses health over time; after 5
hits `poison: ... has used its ...`.

### 26.183 The world's radiation and the needs' stages on the stand-in (2026-12-18, online/need-stages-0)

**What was asked**: the owner's second pick from the list of what a client still decides:
the world round the player (radiation, fire, traps, a fall, the needs' stages).

**What was found** [observed in the code]: a fall is the server's already (§26.31, the
fall credit in `server_holdings`). The needs' values are the server's (§26.31), but
their stages' effects (radiation sickness, the Hardcore penalties, the last stage's
death) were given by the player's game alone: the stand-in had none, so the server
judged the player with its full attributes and no forged game ever died of a need. The
world's radiation was the player's word within `needs::RAD_RISE`: a game that said
nothing took none.

**What it is now**:

- `Game::online_stand_in_radiation` (fnv-game radiation.rs): a stand-in takes the rads
  of the radiation markers and explosion zones where it stands, cut by its Rad
  Resistance, each frame of `needs::tick`; not in godmode. The player's word above the
  server's still counts within `RAD_RISE`, for irradiated water, which the server does
  not see; both are levels, not additions, so nothing is counted twice.
- `Game::online_need_stages` (fnv-game needs.rs): each second the stand-in gets the
  effect of the stage each need and its rads have reached and loses those of the stages
  left (the needs' only in Hardcore), by the spells the actor holds, so a stand-in made
  from a kept character goes on from its stage. The player's game still gives itself
  the same by the server's values (its HUD and words).

**Not done**: fire, traps, drowning and damaging water stay the player's word
(`Progress::Hurt`, at most `HURT_MAX` at once): the server does not run its traps and
hazards on a stand-in, and the owner asked not to guard that hard. Irradiated water on
the server. A stage's effect that takes health at once would be taken twice (the
stand-in's and the player's hurt) [hypothesis: the masters' stages change attributes
and the last kills; not run].

**Checks**: clippy `-D warnings` for fnv-game and nvforever. No build, test or live check
(batch). For the batch's live check: a player walks into a radiation place (Camp
Searchlight), the
server logs `needs: <name> stands in radiation, N rads a second` and later
`needs: <name>'s radiation reaches <stage>`; RadAway brings `has no stage now`; in
Hardcore, long play brings `dehydration reaches ...`; the player's Health bar and the
bar others see agree while sick.

### 26.184 Batch 23: the window's title, the gate's rates, the tables' ids, the weapon's poison, the needs' stages (2026-12-18, online/batch-23)

online/batch-23 = online/p1-server 973544bb0 + online/window-title-0 (26.179) +
online/gate-rates-0 (26.180) + online/table-ids-0 (26.181) + online/weapon-poison-0
(26.182) + online/need-stages-0 (26.183), merged in the cloud (the notes renumbered
there). **Protocol 206, schema 16**, both unchanged: a server and games of batch 22 still
meet these.

**Fixed on the way**:

- 9e088cc7d (needs): the new lines of 26.183 named a stand-in by its reference
  (`needs: 0xFF034001 stands in radiation` [observed]); `needs::tick` is handed the
  players' names now (`needs: Tester1 stands in radiation`).

**Checks**: clippy -D warnings clean (nvforever, nvf-play; fnv-game at the root). Tests:
nvf-net 117 (the golden packets as they were), nvforever `gate::`, `server_config::` and
the title's 32, fnv-game `needs::`, `radiation::`, `weapon_poison::` 8; all pass. The full
engine suite was not run (the owner's choice). No release-quick build: the release build
served the live check too, as in batch 22.

**Live check** (a copy of the server's settings on port 47988, two windowed clients over
the agent bridge, netbots; Tester1 in slot 3 and Tester2 in slot 4 with public ids 1 and
2 in the first run, slots 12 and 13 in the second; no panic):

- 26.179: a client's title goes `NVForever`, `NVForever Online`, `NVForever Online -
  Server`, `NVForever Online - Server - Tester1` within 4 s (the name once the character
  is loaded). `(joining)` was never seen, the window asked every 0.03 s: the link has its
  number as soon as it is there, so the form with no part stands for those 0.3 s. The
  server ran without its window; its title's code is untouched.
- 26.180: no `[gate]`: `server: the gate: the table's own rates`. `chat = [1, 2]`:
  `server: the gate: chat 1/s (burst 2; the table's 4/s, 8)`; five chat lines in a second:
  the first heard, the second dropped by the chat's own "too soon after the last", three
  dropped by `gate: player 13: 3 message(s) dropped (... chat: too often)`; a line 3 s
  later heard. `chats = [1, 2]`: the start ends with `unknown key [gate] "chats" (known:
  state, movement-steps, ...)`; `chat = [0, 2]`: `[gate] chat is two numbers ...: chat =
  [4, 8]`.
- 26.181 (slot 3 and 4, public ids 1 and 2): the slots, each at its machine: `slots
  online: rolled spin 5 for Tester2 at machine 00164239: ... pays 2 x`, the game's `spin 5
  rolled by the host after 0.07s`, `wagers: Tester2 is paid 6 Gomorrah Chip for 3`. The
  roulette wheel, both at one: `roulette online: spin 2 of Tester1's wheel ...: the ball
  stops in 27; pays Tester1 5 -> 10, Tester2 10 -> 20`, `wagers: Tester1 is paid 10 ...`,
  `Tester2 is paid 20 ...`, each screen "27 Red, You win". Arm wrestling in the saloon:
  `arm wrestling: a match starts at 0x00106185 (Tester2 sat down)`, each game `the bout
  begins against Tester2 (online, side 0)` and `... against Tester1 (online, side 1)`,
  `round 1 Won(1) ... winner Tester2` when Tester1 got up.
- 26.182: `holdings: Tester1's WeapNVMachete poisoned with BleakVenom` (the second use;
  the first is the game's question), Bleak Venom 3 -> 2; five hits on Tester2 each
  `combat: 0xFF034001's hit carries the poison BleakVenom`, `hit effect: BleakVenom on
  0xFF034002 by 0xFF034001: DamageHealth -15.0 Health/s for 10 s` (its health 196 -> 2
  after two hits), `poison: 0xFF034001's WeapNVMachete has used its BleakVenom` at the
  fifth, the sixth carried none; Tester1's health stayed 205.
- 26.183 (Camp Searchlight): `needs: ... stands in radiation, 3.1 rads a second` (the
  game's own line: `taking 3.10/s`), `radiation reaches Radiation200` 0.7 s after the
  game's `RAD faded (stage 1 of 5, Radiation200)`, `reaches Radiation400`; eight RadAway:
  `reaches Radiation200`, `has no stage now`, each 2 s after the game's. Tester1 at
  195 of 205 with "Adv. Rad Poison.": its own bar and the bar over its head in Tester2's
  game agree (a picture of both in the shots).
- 11 netbots and both clients (13 players): 30 fps, the frame's work 13 to 14 ms over 80
  s (batch 22: 12.8). Later 50 to 100 ms for a minute while another program's compiler
  (`cl.exe`) took the machine's cores; 15 to 17 ms after it.

**Not checked**: a poisoned hit on an NPC (the same code as a player's body); a poison
with no weapon in hand; the needs' stages in Hardcore (the copy has `hardcore = 'off'`);
a death by the last stage; the server's window beside a client's title; a rate set for a
kind other than chat.

**Seen, not changed** (none from this batch's branches):

- The gate drops honest games' table messages: `gate: player 4: 28 message(s) dropped
  (table game: too often)`, 81 lines in the four minutes at the slots and the wheel (the
  row is 30 a second, a game at the table sends more). The games played on. `[gate]
  table-game = [..]` can lift it now; whether a dropped message can be a bet is not known.
- The game's own words for a poison name the forms by Editor ID on the screen: "Use
  BleakVenom again to poison your WeapNVMachete" (the inventory says Bleak Venom, Machete).
- `tp` of a player getting up from a slot machine's stool: "An admin moved you", and the
  player stays.
- A stand-in takes the place's rads (and the NPCs' hits) while its player still sees the
  loading screen: the server was 10 to 30 rads ahead after each arrival (`radiation 28 not
  taken ... the server's 37`), then the game is told the server's.
- `npc damage 0.1` on the console: the hits on a stand-in stayed 23 to 44.
- One of two netbots of the first run stayed "(not logged in)".

**Test build**: NVForever-online-test, build-id 9e088cc7d: `nvforever.exe` and
`server\examples\server.toml` replaced, the commented `[gate]` block added at the end of
the owner's `server\server.toml` (no value changed), the old files in
NVForever-online-test-backups\batch-23\; the zip NVForever-online-test-9e088cc7d.zip
without `home-*`, `ads_sway.ini` and `server\discord.toml`.

### 26.185 A publish says why it was refused (2026-12-18, online/publish-key-check-0)

The owner's first publish to the rented server (§26.169) ended with "the remote host closed
the connection" (os error 10054) on its first file, with no reason. The server refuses a
request with a wrong key (or any other refusal) and closes the connection while the file is
still coming; a connection closed on unread bytes is reset, and the refusal's text is lost
[hypothesis for that run: the two keys differed; the server's log line says which it was].

- **nvfo-publish** checks the key before it sends a file, with a request that sends nothing
  (`POST /update/apply` with an empty list: 403 a wrong key, 404 updates off, 409 from a
  server that takes the key). A wrong key is said in plain words (the ini's key is not the
  server's `update-key`; restart the server after changing it). This works against a server
  of §26.169 as it is. A connection lost while a file goes names the server's `update:` log
  line.
- **The server** reads and throws away what a refused request was still sending (64 MB at
  most) before it answers, so the refusal arrives: a wrong key, updates off, a file too big,
  a file that could not be written.
- Checked: clippy (nvforever, nvf-online-launcher), the launcher's tests. For the batch: a
  publish with a wrong key against a live server says "the server refused the key".

### 26.186 The server from a console, where its window cannot open (2026-12-18, online/server-cli-0)

The owner (2026-12-18): on the rented server "не открывается сервер с окном". The window
(nvf-server.exe) is drawn through OpenGL (eframe's glow), and a rented Windows server with
no graphics card gives a Remote Desktop session only OpenGL 1.1, so the window cannot be made
and the program ended without a word [hypothesis: not seen on that server; a Mesa
`opengl32.dll` beside the exe would show it]. A new build (§26.169) is put in place by the
window, so a server started from a .cmd there took the files and restarted with nobody to
swap them.

- **nvf-server-cli.exe** (crates/nvf-server/src/cli.rs, a console program): the window's
  work without drawing. It starts nvforever.exe beside it with `server\server.toml` (or the
  file named), prints its log and answers, sends each line typed to it as a command, puts a
  new build in place before each start and the old one back when the new one does not start
  (the window's own `update` module), starts the server again after `restart`, and after it
  ended by itself with a code other than 0, at most 5 times in 10 minutes. `stop` ends both.
  The server shares its console, so Ctrl+C ends both at once (the world not kept first).
- **nvf-server.exe** writes why its window could not open to `nvf-server.log` beside it,
  naming nvf-server-cli.exe.
- Checked: clippy and tests (nvf-server); on Linux with a script standing in for
  nvforever: a command passed on, a restart, a new build put in place and seen running, a
  build that ends at once undone and the old one started. For the batch: nvf-server-cli.exe
  in the test build; a run on Windows with the real server.

### 26.187 Drowning is the server's (2026-12-18, online/world-hurt-0)

**What was asked**: the owner's pick from the list of what a client still decides: the
hurt of the world (fire, traps, water) reckoned by the server from where it has the
stand-in.

**What was found** [observed in the code]: all three reach the server only as the
player's own word, `Progress::Hurt` (a loss within a bound, §25 stage 2): a game that
tells none stands in fire or under water for good. Fire and traps are made by the
player's game alone (the grass fire, the hazards and the traps' scripts run there), so
the server has nothing to reckon them from yet. Water it has: the cells' water is in the
plugins, and the breath's rule is the game's (`fnv_game::breath`).

**What was done** (`online/server/drowning.rs`, the `stand_ins` system):
- Each frame the server takes where it has each player's stand-in (a taken move's
  place) and the water of that exterior cell from the plugins
  (`fnv_world::Cell::water_surface`, by the worldspace the player is in). The server's
  physics water is not used: it is one worldspace's and does not say which space a point
  is in.
- The head ([`EYE_HEIGHT`] over the feet) more than 40 units under the surface is under
  water [design: the margin keeps the server from drowning a swimmer its own game keeps
  at the surface]. The breath by the stand-in's Endurance, then the rule's damage a
  second in hits of a quarter second, dealt to the stand-in (`holdings::hurt_stand_in`);
  the breath is whole again above the water.
- Not for one that breathes water, in godmode, dead, waiting to respawn or away.
- Not twice: a hit is first put down to what the player's own game told of its world in
  the last 3 s (`Kept::world_told`), and what the server deals is credited against the
  hurts that game tells after (`Kept::fall_credit`, as a fall's, §26.31).
- The gate's list of checks (§26.175): the `hurt` row says what is left, and the `hit`
  row no longer names the power and sneak attacks, which are the server's (§26.37); its
  gap is whether a shot hit.

No protocol or schema change; a server-only change.

**Not done**: a placed water volume (an interior's pool, a water plane of a reference),
fire, traps and hazards: there the player's own bounded hurt still stands. They need the
server to run the traps and hazards itself.

**Checked**: clippy for nvforever (`--release --all-targets`, `-D warnings`) clean. Three
unit tests written in `drowning.rs`, not run (the batch: `cargo test -p nvforever
drowning::`). No build, no live check (batch rule).

**Live check for the batch**: a player dives in a lake (Lake Mead, the Colorado) and
stays under: the server's log `drowning: player N (who) under water …`, after the breath
`… out of breath: D health a second on the server`, the health falls at the same pace as
before (not double), on the others' screens too; up for air: `… above water`. A swimmer
at the surface and a wader are not hurt. With `/god`, dead, and with a rebreather
(breathes water) no damage.

### 26.188 A write that fails keeps none of itself, and a flush says so (2026-12-18, online/store-atomic-0)

From the owner's review of 288a9b920 (its P1.1 and P1.2). The number is provisional: a
batch renumbers.

- **A write of the queue is whole or absent.** `Store::apply` ran a batch's writes in one
  transaction and went on after a write that failed, so the steps of it done before the
  failure were committed with the rest: a character's save refused on its second item
  left the new level and the first item only (the review's experiment). Only `Op::Commit`
  had a savepoint of its own. Now every write of the batch has (`alone`): a character's
  save, a container's rows, a move, the world's snapshot, a fact, loose and placed
  references, a property's or a faction's change and the rest. A write that fails keeps
  none of its steps; the batch's other writes stay, as before.
- **A flush is answered with what failed.** `StoreThread::flush` returned nothing and
  `Op::Flush` was answered `()` even when the batch was not committed. Now it returns
  `Result<(), String>`: an error naming every write that was not kept since the flush
  before it (this batch's or an earlier one's: `Store::unflushed`, the newest 32), a batch
  that could not begin or was not committed, or the database's thread gone. An operation
  answered on a reply of its own (`commit` with a receiver: its asker was told) is no
  flush's news. Told once: the next flush is `Ok` again.
- **The server's stop.** `send_on_leaving` said "what is queued is committed" before the
  flush. Now after it, by its answer: `characters: the server stops (...): what was queued
  is committed`, or an error line `NOT everything queued was kept: ...`, and the thread's
  remaining errors are logged (the frame that would read them never comes).

Not done: nothing acts on a failed autosave during play but the log's error line (as
before); the review's P2.1 (`move_items`' decrement of a player's stacks may fall short
without an error; its one caller passes no player changes).

Checked: `cargo test -p nvf-store --lib` 35 of 35 (new:
`a_failed_save_of_a_character_keeps_the_one_before_whole` with the first, a middle and the
last item refused, `a_failed_save_of_items_keeps_the_rows_before`,
`a_flush_tells_of_a_failure_in_an_earlier_batch`); clippy nvf-store and nvforever clean.
No build, no live check (batch). For the live check: a server's stop writes the
"committed" line after the players' saves; nothing else is seen in play. No protocol or
schema change.

### 26.189 A character is read from the database once a session (2026-12-18, online/char-ask-once-0)

From the owner's review of 288a9b920 (its P1.4). The number is provisional: a batch
renumbers.

A game asks for its character every 3 s until the server answers
(`characters::ASK_EVERY`). The server held back only a request that came while the read
was on its way; one that came after it read the database again and put what it read on
the player's stand-in (`Last { to_put: true }`), whatever happened since. The review saw
it as a late request's race. It was wider: the server took the empty request at any time
of a session, so a changed game could send it on purpose and have its stand-in's health
and items put back as last saved [hypothesis: with an item given away or dropped since
the save, a copy of it; not tried live].

- `Kept::asked` says what a request meets: `Reading` (the read is on its way: nothing),
  `Held` (the server has the character this session, or took its sheet), `Making` (none
  kept, the sheet is awaited), `Unknown` (the first request, or a read that failed).
  Only `Unknown` reads the database.
- `Held` is answered with the server's own copy as it is now (`server_character`: the
  stand-in's, with the character's own parts as last kept), sent the way the first answer
  is, and changes nothing on the server: no `Last`, no place to return to, nothing put on
  the stand-in. A game already ready drops the answer, as before; one whose first answer
  was lost takes the current character, not an older one. The log:
  `characters: <name> (player n) asks again: the server's own copy is sent (.. bytes),
  nothing is read`.
- `Making` is told again that none is kept (the empty answer). Before, a request after
  the sheet was taken read the database, found nothing and set the session to making
  again.
- A session's end forgets all of it (`Kept::forget`): the next log-in is read.

Not done (the review's P1.3): a new character is in the database only with its game's
first copy, 5 s after it is ready or at an orderly leave.

Checked: clippy nvforever clean. A test written, not run (the nvforever test binary does
not link in the cloud): `a_character_is_read_from_the_database_once_a_session`; the batch
should run `cargo test -p nvforever characters::`. No build, no live check (batch). For
the live check: two log-ins of a kept character and a new one as before (the "comes
back" line once a session); no "asks again" line in an ordinary join on a fast link. No
protocol or schema change.

### 26.190 Batch 24: the publish's key, the server in a console, drowning, the store's writes, the character asked once (2026-12-18, online/batch-24)

online/batch-24 = online/p1-server 288a9b920 + online/publish-key-check-0 (26.185) +
online/server-cli-0 (26.186) + online/world-hurt-0 (26.187) + online/store-atomic-0
(26.188) + online/char-ask-once-0 (26.189), merged in the cloud (the notes renumbered
there). **Protocol 206, schema 16**, both unchanged: a server and games of batch 23 still
meet these.

**Fixed on the way**:

- ef538c1ea (a test aid): netbot's script has the step `ask`: the bot asks for its
  character again mid-session and notes the server's answer (26.189's check).
- a1f0c9977 (nvf-server-cli): every answer to a command stood twice in the console, as
  the server's answer line and as the log's copy of it (`admin: <text>`) [observed: each
  line of `help` twice]. The console shows the first of the pair (two pipes, no set
  order); a command's echo (`admin: > players`) stays.
- 0addab400 (update): nvfo-publish's check of its key (an empty list) was logged by the
  server as `update: the list from 127.0.0.1 is refused: not a build's list`, a warning on
  every publish [observed]. Now `update: 127.0.0.1 checked its key: it is this server's`;
  the answer is 409 as before.
- 0addab400 (drowning): its lines named the player one above its slot (`player 2
  (Tester1)` beside the accounts' `player 1 logged in as Tester1`) [observed]; the slot
  now. The falls' line (§26.31) counts the same way and was left.

**Checks**: clippy -D warnings clean (root: nvf-online-launcher, nvf-server; engine:
nvf-store, nvf-net, nvforever). Tests: nvf-store `--lib` 35, nvforever `characters::` 7
(with `a_character_is_read_from_the_database_once_a_session`, run for the first time),
`drowning::` 3, nvf-server 3 + nvf-server-cli 5, the launcher 3 + nvfo-publish 5; all
pass. The full engine suite was not run (the owner's choice). No release-quick build: the
release build served the live check too, as in batches 22 and 23.

**Live check** (a copy of the test set with a copy of the server's settings on port
47988, `update-key` set and `update-warn-seconds = 15` there; the server started by
nvf-server-cli.exe; two windowed clients over the agent bridge, netbots; no panic):

- 26.186: `nvf-server-cli.exe` beside nvforever.exe with no argument: `-- server started
  with ...\server\server.toml`, the server's log in the console. `help`, `players`
  (`nobody is on the server`), `say`, `save` (`the world is kept in the database now`),
  `cells`, `tp`, `give`, `god`, `bots` answered. `restart`: `-- server stopped (exit code
  75)`, `-- the server starts again`, the port open again. `stop`: `-- server stopped
  (exit code 0)` and the console program ended too.
- 26.185 and the update through the console: a publish with a wrong key ends before any
  file: `failed: the server refused the key: the key of nvfo-publish.ini is not the
  update-key ...`, the server `update: a request from 127.0.0.1 with a wrong key:
  refused`, no `update\` folder made. With the right key: `the server takes the key`, 3
  files sent, `done: build b24-new1 ready over ef538c1ea: 3 files to put ...`; the console
  `-- update: build b24-new1 put in place over ef538c1ea (3 files put, 0 removed; the old
  ones and the database in ...\backups\2026-12-18_212336-ef538c1ea)`, `-- update: build
  b24-new1 runs`. A broken build (its nvforever.exe a program that ends at once): `--
  server stopped (exit code 1)`, `-- update: build b24-broken did not start (it ended
  (exit code 1)): build b24-new1 and its database are back`, `-- the server starts
  again`, and the old exe (252 MB) and build-id were back.
- 26.187 (Lake Mead, WastelandNV cell (28, 16), surface 2600): a netbot that tells the
  server nothing of its world, put 588 under: `drowning: player 1 (Diver1) under water
  (588 below the surface), breath 10.0 of 10.0 s`, 10 s later `... out of breath: 40
  health a second on the server`, 5 s later `life: Diver1 died ... (the server's word)`.
  A client that swam down by its own moves: the game's `head under water` at 21:58:28.9
  and the server's `under water` at :29, both out of breath 10 s later, the game's `head
  above water` at :42.2 and the server's `above water` at :42; 13 hits of 10.2 in the
  game, health 72 of 205 on both sides after (no `the server's health taken` followed):
  the pace is the game's, not double. A swimmer at the surface (feet 2497) for 22 s: no
  line. On land (Novac, Freeside): none. In godmode 38 s at 600 under: no line, health
  205. Tester2 beside it saw Tester1 under the water (a picture in the shots).
- 26.188: Tester1 given 77 caps and 3 Stimpaks, left and came back: 102 and 103 as
  before it left. The stop: `characters: the server saves Tester1's character (the server
  stops: ...)`, then `characters: the server stops (the game quits): what was queued is
  committed`. With the database file read-only: each failed write named (`characters:
  the database: the world fact qvar of 0x00157B4E could not be kept: attempt to write a
  readonly database`, `accounts: player 1's register as "Asker1" refused: the account
  could not be made (...)`), and the stop `characters: the server stops (the game quits):
  NOT everything queued was kept: the items of container 0x0C000A20 could not be
  forgotten: attempt to write a readonly database; ...`.
- 26.189: `characters: Tester1 (player 1) comes back: 4967 bytes, 8 item rows` once a
  join, again once at the rejoin; no `asks again` line in a client's joins. A scripted
  bot dropped 10 of its 125 caps, told a hurt, then `ask` (and `ask` three times, and
  after a Stimpak used): each `characters: Asker1 (player 2) asks again: the server's own
  copy is sent (727 bytes), nothing is read`; its `sync` after each: caps 115, Stimpaks
  101 after the use, never the 125 of before (the database then held its first copy with
  no item rows). Its second log-in: `comes back: 443 bytes, 5 item rows` with 115 and
  101.
- 10 netbots and both clients (12 players, nine bots logged in): 30 fps, the frame's work
  9.4 ms (median of 80 s; 8.8 to 16.2), 9.7 later (batch 23: 13 to 14 with the clients
  in Novac; here they were at the lake). The stop clean.

**Not checked**: the console program on a computer with no graphics card (the rented
server), and nvf-server.exe's `nvf-server.log` there (the window opens here); Ctrl+C in
the console; five ends in ten minutes; `update::TRIAL`'s 300 s for a build that starts
and says nothing; a publish over the internet; a file refused half sent (too big, a
wrong hash); drowning with a rebreather, in a river, in an interior's water (not the
server's yet); a store's write refused in the middle of a character's save in a live run
(the unit tests have it); a client's own lost first answer (a real game asks once on a
local link).

**Seen, not changed**:

- Out of the water by an admin's `tp` the server dealt 3 hits (0.75 s) more than the
  game: the stand-in stays under until the game's first move from the new place; the
  game took the server's health 6 s later (`holdings: the server's health taken: 72`,
  its own 103).
- Godmode switched off under water: the game, out of breath all the while, drowned its
  player in 5 s (its own hurts, told to the server), while the server's breath began
  whole. The game's breath does not stop in godmode; the server's does.
- A respawn after drowning writes `under water` and `above water` once more in the
  second it comes back: the stand-in is where it died for a frame. No damage (the breath
  is whole).
- `save` on the console answers `the world is kept in the database now` when the
  database refused the write (the errors are in the log beside it).
- `tp <player> BoulderBeachCampground`: `has no marker or door to arrive at`
  (coordinates work).
- One of ten netbots stayed "(not logged in)", as in batch 23.
- A netbot with no script is logged in but never in the world (`tp`: `is not in the
  world yet`): only a scripted one sends its new character.

**Test build**: NVForever-online-test, build-id 0addab400 (the code's commit; this note
came after): `nvforever.exe`, `nvf-server.exe`, `nvfo-publish.exe` and `netbot.exe`
replaced, `nvf-server-cli.exe` added, the README's new section; no settings file touched
(no new key). The old files in NVForever-online-test-backups\batch-24\; the zip
NVForever-online-test-0addab400.zip without `home-*`, `ads_sway.ini`,
`server\discord.toml` and, new, `nvfo-publish.ini` (it holds the rented server's
update-key; the zips of batches 20 to 23 carry it).

### 26.191 A loop of masters moves no plugin (2026-12-18, online/loadorder-loop-0)

From the owner's review of 288a9b920 (its P2.4).

`fnv_esm::loadorder::after_masters` (§26.19: an online server's list, each plugin after
the masters it names) says a loop moves nothing, and its test said so, but the test
failed and was not seen (the engine's and the crates' tests are not run between
batches): of `X.esp` and `Y.esp` naming each other and `Z.esp` after them, the sorter
placed `Z.esp` first, since neither of the loop was ever ready and the first ready
plugin was taken before the first left.

Now the plugins that can be ordered in no way (a loop's, and those that name one of
them) are found first and wait for nothing: they stay where they are among the others,
and `drop_unloadable` says why they go, as before. The others are ordered after their
masters as they were.

Checked: `cargo test -p fnv-esm --lib loadorder` 5 of 5 (the failing test passes; it now
also holds a list with a loop, a plugin that needs the loop and one listed before its
master); clippy fnv-esm clean. No build, no live check (batch); nothing to see in play
without a loop among the server's plugins. No protocol or schema change.

### 26.192 A move that takes more than a character is kept with is not kept (2026-12-18, online/move-items-0)

From the owner's review of 288a9b920 (its P2.1). On top of online/store-atomic-0
(§26.188), which it needs.

`Store::move_items` (§16.3, the way before operations, §26.44) takes each character's
change by form: above 0 added as a row, below 0 taken out of its stacks, oldest first.
When the character was kept with fewer than it put in, the stacks ran out, the rest was
passed over without an error, and the move's other changes were kept: the review's
experiment gave 5 caps for an item the character did not have.

Now a shortfall is an error naming the character, the form and how many are short, and
nothing of the move is kept: the synchronous call drops its transaction, the queue's
`Op::MoveItems` its savepoint (§26.188), and the flush after it says so.

The one caller today, `stash.rs` keeping a container touched elsewhere (a trade, a
restock), passes no character changes, and `respawn.rs` keeps a container with
`save_items`: both replace a container's rows only, whole or not at all since §26.188.
Trades and crafts go by operations (`Store::commit`), which carry whole rows and never
came this way. So nothing in play changes; the hole was the old call's, for whoever used
it next.

Checked: `cargo test -p nvf-store --lib` 36 of 36
(`a_move_keeps_the_container_and_the_character_together` with two short moves, new
`a_queued_move_that_falls_short_keeps_neither_side`); clippy nvf-store clean. No build,
no live check (batch). No protocol or schema change.

### 26.193 The launcher takes an update whole or not at all (2026-12-18, online/launcher-staged-0)

From the owner's review of 288a9b920 (its P2.6, the first half).

`nvfo-launcher` (§26.18) fetched each differing file into `<file>.part` and put it in
place at once, one by one. A fetch that stopped, a file that came wrong or a file held
open left the folder with some files of the new build and some of the old.

- **Staged.** Each differing file goes to `launcher-update/new/<path>.part` (resumed; one
  whole already is kept, so a second try fetches nothing twice) and is checked by its
  SHA-256. The build's own files are not touched until every one is there.
- **Switched in together.** Then each of the build's files moves to
  `launcher-update/old/<path>.old` and the new one takes its place (renames on one
  volume; the running launcher too, as before). A switch that fails puts back what was
  switched, the new files to their `.part` again: "nothing was changed, the build is as
  it was".
- **A switch cut short.** The files to switch are written to
  `launcher-update/applying.tmp` first. A launcher that finds the list at its start (the
  window's, `--update`, `--check`, `--rollback`) puts the build before back and says so.
- **Roll back.** `old/` stays until the next update. The window's **Roll back** and
  `nvfo-launcher --rollback` swap the replaced files in again (the update waits staged);
  files that update added stay. **Play without updating** then starts the build before;
  **Update and play** would take the server's again.
- `launcher-update` is the player's own (`is_players_own`: a server's list naming it is
  refused), `nvfo-publish` leaves it out, and its files end in `.part`, `.old` and `.tmp`,
  which a server never lists (`build_keeps_out`), so a server run from such a folder
  hands none of it out. No change to the server.

Not done (the review's second half): the list and the files still come over plain HTTP
with no signature, so who can stand between a player and the server can hand out any
file. Next: `nvfo-publish` signs the list, the launcher checks it with a key built in.
The disk needs room for the differing files twice (the staged and the kept-back).

Checked: `cargo test -p nvf-online-launcher` (new:
`an_update_is_switched_in_whole_and_rolled_back`, `a_switch_that_fails_changes_nothing`,
`a_switch_cut_short_is_undone_at_the_next_start`); clippy clean. Run in the cloud
against a small HTTP server speaking the server's list (Linux, no window): `--update` of
an empty folder; a second build with one file sent wrong: exit 1, the folder still the
first build whole; `--update` again: only that file fetched, switched to the second;
`--rollback`: the first build back. Not checked: Windows (a file held open by a running
game, the launcher replacing itself), the window's button. For the live check: update
the test folder from the server with the game closed and with it open.

### 26.194 The launcher's look, and the patch notes on top (2026-12-18, online/launcher-look-0)

The owner: "можешь его еще красивее сделать, например с патч ноутом сверху". On top of
online/launcher-staged-0 (§26.193).

- **Patch notes.** A build's folder may hold `patch-notes.txt` (`update::NOTES`): plain
  text the server's owner writes, UTF-8, any language. The server lists and hands it out
  like any other file of the build (nothing changed on the server; `nvfo-publish` sends
  it with the rest). The launcher shows this folder's at its start and, once the server
  answered its list, the server's: read from this folder when it is the same file, else
  fetched by its hash and checked (`fetch_notes`, at most 256 KB), before anything else
  is fetched. So a player reads what the update brings before taking it.
- **Its marks** (`look::marks`): `# words` a title (a build, a day; amber), `## words` a
  heading, `- words` or `* words` a bullet, an empty line a gap, anything else words.
  Nothing more is read into it: no links, no pictures, no HTML.
- **The window** (760 x 720, `look.rs`): the NVForever Online logo on its own dark ground
  as the header (the owner's logo, `assets/logo-online.png`), with the folder's build and
  a framed word beside it: "up to date", "update: build <id>", "asking the server…"; the
  patch notes in a card filling the middle; the server and the game's folder in a card
  under it; **Update and play** as the one amber button, the others (Update, Check, Play
  without updating, Roll back) plain at its right; the fetch's bar in amber; the log
  folded to its last line under **Details** (opened by a click, and by an error). The
  colours are the logo's (dark olive, amber, cream); the font the system's interface font
  (Segoe UI on Windows), as nvf-launcher takes it, since the notes may be in any language.
- **Asked at its start.** With a server remembered, the window asks it once as it opens
  (the same as **Check**: its list and its notes, nothing fetched), so the header says
  whether an update waits.

For the owner: write `patch-notes.txt` in the test build's folder (the newest build on
top) before `nvfo-publish`; a build without the file shows "No patch notes yet."

Checked: `cargo test -p nvf-online-launcher` (new: `the_notes_marks_are_read`), clippy
clean. Seen in the cloud under a virtual display against a small HTTP server speaking the
server's list (Linux, software OpenGL): the window with Russian notes, the "update:
build ..." word, the fields (the picture: project files, launcher-look/). Not checked:
Windows (Segoe UI, the Browse… button), a long fetch's bar, the window at its smallest.

### 26.195 Only a build its owner signed is taken (2026-12-19, online/launcher-signed-0)

From the owner's review of 288a9b920 (its P2.6, the second half). On top of
online/launcher-look-0 (§26.194). The owner: "да ключ у меня пусть будет".

The server's file port is plain HTTP (§26.18): its list and its files come unprotected,
and the hashes in the list say only that a file is the one the list names. Who stands
between a player and the server (or holds the server) could hand the launcher any
program. Now the owner signs a build and the launcher takes nothing else
(`crates/nvf-online-launcher/src/trust.rs`).

- **The key.** Ed25519 (`ed25519-dalek`). The signing key is one line of the owner's
  `nvfo-publish.ini`, `sign-key = <64 hex>`: on the owner's computer only, never in the
  repository, never sent (the file is the owner's own: no server lists it, no launcher
  takes it). `nvfo-publish --make-key` makes one (one there already is kept) and says its
  public key; `--public-key` says it again. The owner's was made on his computer on
  2026-12-19 (by openssl there, the same 32 bytes ed25519-dalek reads: checked with a
  throwaway key); its public key is built into the launcher, `trust::OWNER_KEYS`
  (`4f3a4d7e…c906`). A list of keys, any one of them, so a key can be changed over two
  builds. Another server's owner builds a launcher with its own key; with none
  (`OWNER_KEYS` empty) a launcher checks nothing.
- **Signing.** `nvfo-publish` writes `build-signature.txt` into the build's folder before
  it lists it: the build's list as the server would say it (`nvf-build 1`, `id`, a line a
  file: hash, size, path; the signature's own file left out) and a last line
  `signature <hex>` over every byte before it. Always before sending; `nvfo-publish
  --sign` only signs (a server run from the folder itself). The file is one of the
  build's and goes to the server and to players like the others: no change to the server.
  With no `sign-key` the build is sent unsigned and the tool says so (a signature left by
  an older build is removed).
- **Checking.** The launcher takes the server's list only to find the signature's file,
  fetches it by its hash, checks the signature with its keys and that the signed build's
  name is the one the server says, and then goes on with only the files the signed list
  names with the same hash and size (and the signature's file). A file the server lists
  that the owner did not sign (changed, or added) is left out and counted in the log. No
  signature, a wrong one or another build's: nothing is fetched, with the reason. The
  patch notes are read the same way (§26.194), so they are the owner's too.
- **This computer.** A server at 127.0.0.1 or localhost is not asked for a signature
  (nobody stands between; the owner's own tries and the batches' live checks go on).
- **What it does not close.** The game's own link has its own keys (§20); the server's
  mods handed out for `Data` (§26.24) come over the same port unsigned; a player's first
  launcher is as trustworthy as where it came from. Who holds the signing key can sign
  anything: if it is lost or leaked, a new key means a new launcher handed to every
  player by hand.

For the owner and the batches: a test build put on the server must be signed on the
owner's computer (`nvfo-publish` does it as it sends). Players get the new launcher from
the same signed build, so the order is: publish the build that holds this launcher (old
launchers take it as before), and from then on every build must be signed.

Checked: `cargo test -p nvf-online-launcher` (new: `a_list_signed_by_the_owner_is_taken_and_no_other`,
`only_what_the_owner_signed_is_fetched`, `this_computer_is_told_from_the_others`), clippy
clean. Run in the cloud with a throwaway key built in, against a small HTTP server on
the machine's own address (Linux): a signed build is taken; a file changed on the server
after signing is left out, the folder keeping its own; the signature removed: exit 1,
"not signed"; a signature changed: exit 1, "not the server's owner's"; the same unsigned
build from 127.0.0.1 is taken. Not checked: Windows, the owner's own key end to end
(`nvfo-publish --public-key` on his computer must say the key above).
`cargo deny check` on the root workspace: licenses, bans and sources ok with the new
crates; advisories fail on yanked `serde` 1.0.229 and `pin-project-lite` 0.2.17, which
were in the lock before this branch.

### 26.196 A new character is in the database before its player is let in (2026-12-19, online/new-char-saved-0)

From the owner's review of 288a9b920 (its P1.3). From p1-server c138854f8.

A taken sheet (§17.3) let the player in at once (`Kept::made_here`,
`Sessions::character_loaded`) with nothing in the database: the first row came with its
game's first copy, 5 s after it was ready (`characters::SAVE_EVERY`'s first), or at an
orderly leave. A link lost in between left an account with no character, and the menus
again at the next log-in.

- **Made on the server.** `creation::new_character`: the game's own player as it starts
  with the sheet put on it by the menus' own steps (`Sheet::apply`, run as the player with
  `OnlineCharacter::as_player`), carrying nothing, standing nowhere, no experience.
- **Kept, then let in.** The row goes to the database with the account and the public id
  reserved for it (`Kept::making_id`), and the same queue is asked to read it back
  (`StoreThread::load_character`: answered once the write before it is committed, or with
  why it was not; a failed write keeps none of itself since §26.188). Only on that answer
  does the player get its `SheetAnswer`, `made_here` and `character_loaded`
  (`Creation::pending`). Not kept: an error line and "the server could not keep the
  character: try again"; the session stays making, so the sheet can be sent again. A
  second sheet while the first is on its way is not taken. A session that ends meanwhile
  is dropped from the list; its character, if kept, is there at the next log-in.
- **Nothing else changes in a session.** The server still takes the game's first copy as
  the character (`characters`: "first character here is as its game made it"); the row
  made here is what stands in the database until then. The kit still waits for that copy
  (`ops::give_player`).
- **Coming back before it ever entered.** A kept character with no place, no item rows
  and no experience (`characters::never_entered`) is the row made here: at its first
  answer of a visit it is sent to the first-join point with the starting kit, as a new
  one is (`Kept::new_here`), not left without a place. The kit it was owed the first time
  was never given (it waited for a copy that never came), so it is given once.
- No database, or the character could not be made from the sheet on the server (logged):
  as before, let in at once and kept with its game's first copy.

Not done [design]: the server's character made here is not yet the one the player plays
(the game's first copy still replaces it; the review asks for that too, and for the
starting items in the same write: the kit is an operation of its own, kept at once when
given).

Checked: clippy nvforever clean. A test written, not run (the nvforever test binary does
not link in the cloud): `only_a_character_never_in_the_world_starts_as_new`; the batch
should run `cargo test -p nvforever characters::`. No build, no live check (batch). For
the live check: a new account makes a character: the server's log says `creation: ...'s
new character is in the database: it is let in` before `life: ... is new here`, and it
plays as before; then a new account whose game is closed (the process ended) right after
the menus: at the next log-in no menus, `characters: ... was made and never entered the
world`, the first-join point, the kit once. No protocol or schema change.

### 26.197 Mobs and loot always come back: interiors, and with players beside them (2026-12-18, online/interior-respawn-0)

Owner's report (2026-12-18): "in the mod's ESP the mobs and the loot do not respawn",
then: "loot and mobs must always respawn, even with a player beside them".

- **Cause** [read in the code, not yet seen live]: nothing in the respawn looks at which
  plugin a reference is from; the plugins' places are interiors, and that is what it was.
  A dead actor with Respawn and a changed container whose cell no player's area held
  waited for the cell reset (§26.28, "its cell is not loaded"). The cell reset counts
  `iHoursToRespawnCell` (72 game hours, 2.4 real hours at timescale 30) from when the last
  player left, so every visit started it again; and while a player is inside an interior,
  every object in it was "seen" (§26.28). An interior entered more often than once in 2.4
  hours therefore never got its mobs or its containers back, however long ago they were
  killed or emptied. Outdoors the same objects came back, their cell loaded and the
  player far enough [observed in the owner's logs of 2026-12-16/17: only exterior
  references in the `respawn: ... back alive` lines; those runs were short, so they do
  not prove it].
- **Change 1**: `Game::respawn_waits` no longer holds an object for its cell being away
  (`Wait::CellAway` gone): once its own clock has run out it is reset where it is, as
  unique actors, locks and loose items already were. The cell reset is as before and
  still stops the clocks of what it makes anew.
- **Change 2** (the owner's rule): the clocks of mobs and loot no longer wait until no
  player sees the object (`respawn::waits_unseen`): a dead actor (Respawn or `unique`)
  comes back alive at its place, a container goes back to its contents (the world loot's,
  §26.161, rolled again) and a taken loose item lies again as soon as the clock has run
  out, whoever stands by. Still waiting for nobody to see them: a lock locking again
  (`Unlocked`), a body taken away (`Corpse`) and dropped items (`dropped-minutes`);
  `see-distance` is theirs alone now. A "Never Resets" zone and a kept cell (a player's
  house) still reset nothing.
- The `respawn` command no longer answers "its cell is not loaded", nor "a player sees
  it" for mobs and loot. tools/online/server/server.toml's `[respawn]` comments say the
  new rule (the owner's own server.toml: comments only, no key changed).
- **Checked**: clippy (`-D warnings`) of fnv-game and nvforever. Not run live: for the
  batch, in a plugin's interior kill a Respawn mob, empty a container, stay inside,
  `time +73`: both back within 2 s; the same with a container's window open (its view
  should show the new contents) and with the mob's body being looted.

### 26.198 A recipe's skill is the server's; a sale's price by the units held is noted (2026-12-18, online/barter-check-0)

**What was asked**: the owner's next pick from the list of what a client still decides:
barter and repair.

**What was found** [observed in the code]: the prices are the server's already (§26.35:
the Barter skill of the server's character, the vendors file, the scripts' hook). What
is left is the item's condition and mods: the server moves form and count, and a
player's game keeps the condition of its own units (`SyncBody` carries counts; only a
worn item's fall is told, `intent::WEAR`). So a sale is bounded by the item at full
condition with every mod (`unit_most`): a forged game sells a broken weapon at the
price of a whole one. A repair (the Pip-Boy's, a kit's, a vendor's) is made by the
player's game alone and never reaches the server (`holdings`: "only a fall is taken"),
so it is lost at the next join. A recipe's skill was not asked.

**What it is now**:

- `craft` asks the recipe's skill of the player's character on the server
  (`as_character`, the capped actor value); below it the recipe is refused ("Your skill
  is too low for that") and written to the audit.
- `barter` reckons what the sale fetches by the units the stand-in holds (`held_most`:
  its dearest units of each form, at their own condition and mods). A barter paid above
  that is **made as before** but logged (`trade: ... the units its character holds on
  the server fetch N`) and written to the audit as `noted`. No refusal: the two sides'
  conditions part honestly today (a repair, a looted unit's condition).

**Not done, the next step**: the units' condition and mods as the server's own: told to
the player's game with its inventory, moved with the unit in a barter, a stash and a
drop, and a repair asked of the server (the parts or the caps taken there). With it the
note above becomes a refusal. A recipe's conditions.

**Checks**: clippy `-D warnings` for nvforever. No build, test or live check (batch). For
the batch's live check: a recipe with a skill above the character's is refused with the
line above (an honest menu does not offer it, so by a character whose skill a chem
raised and lost, or not at all); selling a worn weapon logs nothing when the server's
condition is the game's, or the `noted` line when they part.

### 26.199 A repair is made by the server (2026-12-19, online/repair-server-0)

**What was asked**: after §26.198 the owner said yes to the next step: the condition of
a player's items and their repair on the server (a protocol change allowed).

**What was wrong** [observed in the code]: a repair was made by the player's game alone.
The server heard only that the part was gone (a spend) or the caps were (a spend too,
not given to the vendor), and took no rise in condition (`holdings::apply`,
`intent::WEAR`: only a fall): the item was as worn as before on the server, so at the
next join, and at the server's price of it.

**What it is now** (protocol 207):

- The player's game notes each repair it makes (`nvf_play::online::repairs`: the
  Pip-Boy's with a like item or a kit from its list, the repair services' by a vendor)
  and its items' watch tells it at once: `intent::REPAIR_PART` / `REPAIR_KIT` /
  `REPAIR_VENDOR` (what with) then `intent::REPAIR` (the item, its unit's condition
  before). The part, the kit and the caps are excused: they are the server's to take.
- The server (`characters::server_repair`) makes the repair on the stand-in by its own
  rules: the unit of the item nearest the condition told; a part must be on the item's
  repair list (or Jury Rigging's, by the character's perks on the server) and a spare
  unit of it held, the gain by the game's formula at the character's Repair skill on
  the server; a kit only for a weapon, by the kit's rule; a vendor within reach, by the
  vendor's Repair skill and the game's price, the caps moved from the stand-in to the
  vendor. What the player's game reckoned is not asked.
- A repair the server refuses (`holdings: ... refused`) leaves the server's unit as it
  was; the part or caps the game took come back with the next inventory check.

**Not done**: the server's conditions are not told to a running game (it has its own
reckoning, the same by the same skill; a refused repair shows repaired until the next
join). The units' condition in the other moves (a barter, a stash, a drop: form and
count), so §26.198's price by the units held stays a note in the log. A kit used as an
aid item goes as any use (`Game::consume` on the stand-in), as before. The Barter
discount tweak of a vendor's price is the player's own and is not the server's price.

**Checks**: clippy `-D warnings` for nvf-net, nvf-play and nvforever; nvf-net's
`intents_out_of_range_are_dropped` and the golden packets run. The new
`holdings::tests::a_repair_takes_a_spare_part_and_raises_the_unit_told` is written, not
run (batch: `cargo test -p nvforever holdings::`). No build or live check (batch). For
the batch's live check: repair a worn weapon in the Pip-Boy with a second one: the
server logs `holdings: <name>'s <item> repaired 40% -> 55% with <part> (Repair N)`;
leave and join again: the condition is the repaired one. The same at a repairing vendor
(`... by <vendor> for N caps`), the vendor holding the caps after.

### 26.200 An item's condition goes with it (2026-12-19, online/unit-condition-0)

**What was asked**: after §26.199 the owner said yes to the rest: an item keeps its
condition through a barter, a container and a drop, and a worn item sold at a whole
one's price is refused.

**What was found** [observed in the code]: the server's moves already carry a unit's
condition and mods from holder to holder (`ops::apply`'s pool), and a drop names its
unit (`How::Like`, §26.41). What was missing: *which* units a barter or a container move
takes (any, `Inventory::take`), and the player's game never learned the server's units:
a container's view was form and count (the game kept its own roll's condition, a
merchant's goods showed whole), and so was the inventory sent at a sync.

**What it is now** (protocol 208):

- **A barter**: the game sends the rows it sells and buys (`Trade::Units`: item, count,
  condition, mods) just before the barter. The server checks they add up to the
  barter's lines, takes those units (`ops::take_rows`: the like ones it holds, by
  `take_like`) and prices them as it holds them (`trade::rows_worth`, on a copy of the
  holder's items by the same taking): caps above that (a hundredth and a cap of slack)
  are refused, "Not the price of those items as the server holds them". A barter
  without rows (a bot) is made as before, at the bounds, and §26.198's note stays for it.
- **A container**: the server tells the units that are not plain before each view
  (`Stash::Units`, the vault's too), and the game lists them so (`stash::with_units`);
  a merchant's goods show the condition the server holds them at. A take or a put
  names the units it moved (`Stash::Units` from the game, by the difference of the
  container's units), and the server moves those (`stash_move_units`).
- **The player's items**: a whole sync of the character (`SyncBody::units`) carries the
  units that are not plain; the game takes them with the counts.

**Not done**: the sync after two parted checksums sends counts alone (the checksum is
form and count: units that part in condition only are not found; the next join gives
the server's). A worn unit's condition is told only as it falls (`intent::WEAR`). A
pocket's view keeps this game's units. A glance (`Stash::Glance`) is counts.

**Checks**: clippy `-D warnings` for nvf-net, nvf-play and nvforever; nvf-net's stash,
trade and golden packets tests run (golden packets rewritten for 208). No nvforever
test, build or live check (batch). For the batch's live check: two pistols of unlike
condition in a crate: take the better one, the server logs the take and a rejoin shows
the same one; sell a worn weapon: the menu's price is taken (`trade: ... traded`); with
`NVF_PLAY_TEST_BARTER_OVERASK=50` the barter is refused with the line above; a
merchant's worn goods show worn and cost less than whole ones.

### 26.201 Batch 25: the load order's loop, the launcher's update and signature, the new character, interiors' respawn, repairs and conditions on the server (2026-12-19, online/batch-25)

online/batch-25 = online/p1-server c138854f8 + online/loadorder-loop-0 (26.191) +
online/move-items-0 (26.192) + online/launcher-signed-0 (26.193 staged, 26.194 look,
26.195 signed) + online/new-char-saved-0 (26.196) + online/interior-respawn-0 (26.197) +
online/unit-condition-0 (26.198 barter check, 26.199 repair, 26.200 conditions), merged
in the cloud (the notes renumbered there). **Protocol 208** (207 and 208 are this
batch's: a server and games of batch 24 do not meet these), **schema 16**, unchanged.

**Fixed on the way** (each found by the live check):

- de08ba6eb (26.196): a new account's game killed in the seconds after its character was
  made, and logged in again within the session's wait (the old session was still held):
  the server neither sent the character nor read it (`Asked::Held` with no copy of the
  game's yet), so the game stood with no answer, no start kit, and nothing was kept until
  that session ended (`ended before its character came: 1 gift(s) not given`)
  [observed]. Such an ask now reads the row made with the sheet (`characters: <name>
  asks again before its game's first copy came: the character made here is read`).
- 32a62d63b (26.197): a loot preset's container that came back with a player beside it
  stayed empty: the respawn made it anew (`back to its contents`, its plugin's contents:
  none), and the loot round fills only a container with no contents of its own yet
  [observed: MPtrailscontainer, 0 stacks after `time +73`]. The respawn names such a
  container to the loot round (`world_loot::made_anew`), which fills it at once.
- bb2c82364 (26.199): the stand-in put on *any* unit of an item, a whole one first, when
  the player's game put on a worn one of two: a fall went to the wrong unit, and a swap
  to a worse unit of the same item went as a fall of the worn one. An equip intent's
  value is the unit's condition now (times `CONDITION_SCALE`, and one; 0: not told, as a
  bot sends), the server wears the unit nearest it (`holdings::wear_unit`), and a swap of
  the worn unit for another of the same item is told as that.
- ed69e4e08 (26.199): a Weapon Repair Kit used from the Aid list (the game's own way;
  kits stand in the repair list only with a tweak) repaired nothing on the server: its
  script repairs the player's weapon and the server has no player, so the kit was taken
  and the repair lost at the next join [observed: 80% -> 90% in the game, 80% after a
  rejoin]. Such a use is the server's repair by a kit on the stand-in's weapon in hand.
- 1a1e4f756 (26.200): a body's view told neither what the body wears nor whole units,
  and a player's game rolls the condition of a body's weapon and apparel itself: Sunny
  Smiles's rifle was 30% in the game that looted it and 40% on the server [observed]; a
  sale of such a unit at the game's price is refused when the game's roll is the better
  one (the risk 26.200 named). A body's view tells its worn units and every weapon and
  piece of apparel now (`stash::told_view_units`), and the game takes them, the worn
  ones still worn (`with_units_worn`).
- de865195f: a unit test's expectation (an equip intent's value), test only.

**Checks**: clippy -D warnings clean (root: fnv-esm, fnv-game, nvf-online-launcher,
nvf-server, nvf-discord, fnvtool; engine: nvf-net, nvf-store, nvf-play, nvforever, all
targets; nvforever and nvf-net again after the fixes). Tests: fnv-esm `loadorder` 5,
nvf-online-launcher 10 + 11, nvf-store `--lib` 36 (with 26.192's), nvf-net 117 (the
golden packets at 208), nvforever `characters::` 8 (with
`only_a_character_never_in_the_world_starts_as_new`), `holdings::` 9 (two new),
`online::stash::` 1 (new); all pass. The full engine suite was not run (the owner's
choice). No release-quick build: the release build served the live check, as before.

**Live check** (a copy of the test set and of the server's settings on port 47988, one
or two windowed clients over the agent bridge at a time, netbots; no panic):

- 26.191 **PASS**: a second server with four more plugins, two of them each the other's
  master: `plugin LoopX.esp left out: requires master LoopY.esp, which loads after it`,
  LoopY.esp and NeedsLoop.esp (their dependant) left out the same way, no `moved` line,
  LoopZ.esp loaded in its place (load order 21), the server up.
- 26.192: its unit tests (nvf-store) pass; **no live check**.
- 26.193 **PASS** (never run on Windows before; nvfo-launcher.exe `--update` in copies,
  a local server and a proxy in front of its HTTP port): an empty folder takes 96 files,
  staged in `launcher-update\new` and switched whole. The link cut inside one file: exit
  1, the folder still the old build whole, the `.part` files kept; the next try asks only
  the rest (`Range: bytes=211712-`) and switches. A file that came wrong (`its SHA-256
  differs`) and a file held open by another program (`cannot be replaced ... nothing was
  changed`): the folder as before. A journal left by a half-made switch: `an update had
  stopped midway: the build before it is back`. `--rollback`: the build before is back
  (5 files); the button the same (`rolled back to build b25-A`). The launcher replaces
  itself (`the launcher replaced`).
- 26.194 **PASS**: the window on Windows with the logo, patch-notes.txt (Russian) on top
  before the update, the `update: build b25-B` mark, the Update button, then `up to date`
  (pictures in the shots).
- 26.195 **PASS** (a throwaway key from `nvfo-publish --make-key`, a launcher built with
  its public key, the server asked through the LAN address 10.244.10.17): a signed build
  is taken; an unsigned one refused (`not signed by the server's owner`); a changed
  signature refused (`not the server's owner's`); the owner's launcher refuses the build
  signed with the test key; a file changed after the signing is left out (`1 files ...
  left out`) and the rest taken. Over 127.0.0.1 no signature is asked.
- 26.196 **PASS** after the fix: `creation: b25a's new character is in the database: it
  is let in` before `life: b25a is new here`, the row made that second. A game killed in
  that second and logged in within a minute: no menus, the lines above, the kit once (5
  stacks); the same after the session had closed (`was made and never entered the world:
  it starts at the first-join point`).
- 26.197 **PASS** after the fix: with the player inside, `time +73`: the owner's bunker
  (abbunker.esp) `respawn: CrTurret02Enclave ... back alive at its place, 73.8 h after it
  died (no Respawn)`; the trails interior (goodspringstrail) a rat back alive, and its
  loot box `respawn: MPtrailscontainer 0x0D000D08 ... back to its contents`, `world
  loot: ... from [trails]: 1 x StealthBoy, 1 x RadAway, 30 x Ammo9mm`, the open window
  showing them; vanilla (Goodsprings Schoolhouse) a mantis back alive, and Sunny Smiles
  in the saloon (`GSSunnySmiles ... back alive`).
- 26.198 the price check **PASS**: with `NVF_PLAY_TEST_BARTER_OVERASK=50` a 30% Leather
  Armor: `trade: Tester1 asked 67 caps (the server's prices allow 18 ...): refused`, the
  menu `Not the price of those items as the server holds them`. Honest sales are **not**
  refused: a pistol at 80% and an armour at 30% `traded ...: 62 caps (at most 63)`;
  three rifles looted from a body (15%, 30%, 40%) `23 caps (at most 24)`. The recipe's
  skill: not checked.
- 26.199 **PASS** after the fixes: the Pip-Boy `holdings: Tester1's 9mm Pistol repaired
  70% -> 80% with 9mm Pistol (Repair 15)`, 80% after a rejoin; a kit `repaired 50% ->
  60% with a kit (Repair 15)`, 60% after a rejoin, the kit gone; a vendor `Varmint Rifle
  repaired 5% -> 15% by Chet for 15 caps (its Repair 15)`, the caps 659 -> 644.
- 26.200 **PASS** after the fix: the conditions (pistol 50%, rifle 15%, armour 30%) the
  same after a rejoin and after a server restart; through a toolbox (the worn pistol and
  the whole one as two rows, the worn one taken back at 50%), a drop and a pick-up
  (`dropped ... keeps its condition Some(0.5) and mods 0`), a body (the server's 77% in
  the game that looted it), a barter (the merchant's goods show the units sold to it at
  their price: a pistol at 97, armours at 36 and 27). Mods: not checked live.
- 10 netbots and both clients (12 players, nine bots logged in): 30 fps, the frame's work
  12.5 ms (median of 80 s; 11.8 to 26.9; batch 24: 9.4 with the clients at the lake,
  batch 23: 13 to 14; here both stood in Goodsprings). The stop clean (`what was queued
  is committed`). No ERROR line, no panic; the new kinds of WARN against batch 24's logs
  are the refusals asked for (the over-asked trade, a test's refused sheet) and cells
  not visited then (`clutter pose`, `furniture`).

**Not checked**: 26.192 live; a recipe above the character's skill (an honest menu does
not offer it); a weapon's mods through a barter, a container, a drop and a body (the
same path as the condition; the unit tests); a vanilla container with the Respawns flag
with a player beside it (the Schoolhouse's have none); the launcher's update while a
program of the folder runs; a publish to a rented server and the owner's own key (never
opened: the owner signs with `nvfo-publish` when he publishes); the launcher's window on
a small screen.

**Seen, not changed**:

- After Roll back the launcher's window keeps the newer build's notes and shows no
  `update` mark until the next check; Details did not open the log on a posted click.
- A file left out of a signed build (changed after the signing) leaves a folder named by
  the new build with one old file (by design, 26.195).
- The barter menu's purse of the merchant right after a sale shows the caps taken twice
  (630 -> 506 for 62 caps; 568 at the next opening, the server's).
- A container emptied in the trails interior by the unfixed build stays empty in that
  database (no contents, no clock): only a database a build between 2dbfe0861 and
  32a62d63b ran on.
- Chet's dialogue lists only the daily ask for a player over the bridge (barter and the
  repair menu were opened by test aids).
- `replication desync: player N holds Door 0x0C000B31 unlike the host (its own change):
  sent again`, repeating while a player stands in the bunker.
- `The server moved you back: there is no way there.` once at a first join; the bots'
  `move refused: ... in the air` as before.
- One of ten netbots stayed "(not logged in)", as in batches 23 and 24.
- Two games and the server beside a release build of nvforever run this PC out of
  memory (a rustc at 7 GB): the build failed once, a game once.

**Test build**: code 1a1e4f756 (de865195f is a test's expectation, then this note),
Desktop\NVForever-online-test and NVForever-online-test-1a1e4f756.zip beside it.

### 26.202 Scripts' variables by character, by character and NPC, by party (2026-12-19, online/quest-vars-0)

The owner's ask of 2026-12-18, after a look at how FOnline keeps a quest's state (a number
per player, per player and NPC, or for the world; rotators/fo2238's `_vars.fos`) [observed:
that repository's files]: the same three scopes for the server's Lua, the first step (Q1)
of the quests' plan (dialogue asking Lua, kept timers, a `quest` module and the "farm"
follow). No protocol change, no schema change.

- **In a script** (`nvf_lua::api::Vars`): `p:vars()` is the character's variables,
  `p:vars("MPTraderBuster")` its with the NPC named (any name, lower-cased), and
  `p:party_vars()` its party's (in no party: the character's own, apart from `p:vars()`).
  `v.name` reads, `v.name = value` writes, nil deletes, `v()` lists the names, `#v` counts
  them; 64 names a scope, a name of 64 bytes, a value as the store's (64 KB of JSON).
- **Kept** as rows of the package's own store (`script_kv`), under keys that start with
  `nvf_lua::VARS_MARK` (U+0001): `p/<character>/<name>`, `n/<character>/<with>/<name>`,
  `g/<party>/<name>`. `nvf.store.get`, `set` and `keys` neither read, write nor list such
  a key, so a script reaches a variable only through its scope. By character, not by
  session: a handle of a player who left still reads them, and they are there after a
  restart. A party's are dropped at the server's start (`Host::load_store` deletes the
  rows): a party is not kept across a restart (§23), so its number means another party.
- **Not done**: a deleted character's variables stay in the table; a disbanded party's
  stay until the restart; every package's variables of every character are in memory
  while the server runs (as the store is), which is small for hundreds of characters and
  wants a table of its own for many thousands.
- **Checked**: `cargo test -p nvf-lua` (14, the new `scoped_variables`: the three scopes
  apart, a forged store key refused, the rows written, a party's row of the database
  deleted) and clippy of `nvf-lua`. Not checked live: the batch's check is a package that
  counts a command's uses in `p:vars()`, a leave and a join, a restart of the server.

### 26.203 A dialogue topic asks a script, and tells it (2026-12-19, online/dialogue-lua-0)

The second step (Q2) of the quests' plan (26.202): what FOnline's dialogues do with a
demand and a result on an answer [observed: rotators/fo2238's `.fodlg` files and
`dialog.fos`], for a GECK topic of the server's plugin. No protocol change, no schema
change; the client knows nothing of it, since a server's player's talk runs on the
server (`fnv_game::personal`).

- **In a script**: `nvf.dialogue.gate(topic, function(p, npc) ... end)` (permission
  `quests`) and `nvf.dialogue.on(topic, function(p, npc) ... end)`, the topic by its
  Editor ID (a line, an INFO, has none in the data files, a topic has), `npc` the actor
  spoken with (`reference`, `base`, `edid`, `name`). 128 topics a package each.
- **Gated** (`fnv_game::line_rules`, `Game::topic_shut` in `Game::offer`): a gated topic
  is left out of a player's list of choices unless the server holds it open for that
  player (`LineRules::open`). The topic's own conditions hold as before, the gate only
  takes away. With no player as the subject a gated topic is not offered. The actor's
  first line (the greeting) is not a choice and is not gated.
- **Asked** (`scripting::topics`): the server asks a talking player's gates when its talk
  starts or turns to another actor, and every 0.25 s while it lasts (`Host::gate`: every
  package gating the topic must say yes, each within the hook's time; a gate that fails
  or is cut says no and counts a strike). A list of choices is built when the actor's
  line ends, so the first asking comes before the first list. The view is kept fresh
  while anyone talks and a topic is gated. A player not talking has no topic open.
- **Heard**: a choice of a heard topic (`Game::choose`, `LineRules::chosen`) is told to
  the packages hearing it (the event `dialogue`), with the actor. The answer between the
  asking and the choice can be up to 0.25 s old: a listener that pays out checks again.
- **Not done**: a gate on the greeting; a script changing the line's text; a gate for
  conversations between actors.
- **Checked**: `cargo test -p nvf-lua` (14: the new `a_topic_s_gate_and_its_listener`),
  `cargo test -p fnv-game --test integration an_online_servers` (the new
  `an_online_servers_script_gates_a_topic_and_hears_it_chosen`: shut for a player nobody
  opened it for, for another's opening and with no player; open: offered and its choice
  noted), clippy of `fnv-game`, `nvf-lua` and `nvforever`. Seen: a hook's 0.5 ms is cut
  now and then on a busy machine (1 run of 12 in the cloud; `hooks_answer_in_turn` fails
  the same way, on `online/p1-server` too by its code), which hides a gated topic for a
  quarter second and counts a strike. Not checked live: the batch's check is a plugin
  topic gated on an item, a player without the item (not listed), with it (listed, the
  listener's payout), and two players talking to the same actor at once.

### 26.204 Scripts' timers kept across a restart (2026-12-19, online/quest-timers-0)

The third step (Q3) of the quests' plan (26.202), on top of 26.202's branch: what
FOnline's `CreateTimeEvent` with its save flag does [observed: rotators/fo2238's
`utils.fos`, `SetQuestGarbager`]. `nvf.after` and `nvf.every` live in the package's Lua
state and are gone at a reload or a restart; a quest's "again in a day" must not be. No
protocol change, no schema change.

- **In a script**: `p:timer(name, seconds, data?)` (the player's character's) and
  `nvf.timer(name, seconds, data?)` (the server's own); `seconds` nil takes the timer
  away; `p:timer_left(name)`, `nvf.timer_left(name)`. The package hears
  `timer(p, name, data)`, `p` nil for the server's own.
- **Kept** as rows of the package's store (26.202's way), under `nvf_lua::TIMERS`
  (`U+0001 t/<character>/<name>`, `-` for the server's own), the value
  `{"due": <real seconds>, "data": ...}`. 32 timers an owner, a year at most.
- **Due** (`Host::kept_timers_due`, once a second): by the real clock, so the time the
  server was down counts. The server's own run with nobody on; a character's only while
  it plays (in the view and ready), so one that came due while it was away runs when it
  is back. A due timer's row goes before its event is queued: it runs once.
- **Not done**: a timer by the game's clock; a repeating kept timer (the listener sets it
  again).
- **Checked**: `cargo test -p nvf-lua` (15: the new `kept_timers`: not due, the server's
  own without anyone, a player's waiting while away and running once back, the rows
  written and deleted) and clippy of `nvf-lua`; `cargo check -p nvforever`. Not checked
  live: the batch's check is a timer of 30 s set by a command, the server restarted
  within them, the event after the restart.

### 26.205 Quests and farms in Lua: the `quests` package (2026-12-19, online/quest-module-0)

The fourth step (Q4) of the quests' plan (26.202), on top of 26.202 (variables), 26.203
(topics' gates) and 26.204 (kept timers), which the branch merges: what FOnline does with
a quest variable and a library of ready demands and results [observed: rotators/fo2238's
`dialog.fos`, `_vars.fos`], and its "farm", a location one player or group clears of
animals for XP while nobody else can take it (the owner's words, 2026-12-19). Server only:
no protocol change, no schema change.

- **What the engine got** (`nvf-lua`, `server::scripting`), because Lua could not do it:
  - `nvf.world.spawn(form, count, place, tag)`: the references the spawn made are told to
    the host (`Host::spawned`; the server takes those created from
    `World::next_created` on) and kept as a row of the package's store under
    `nvf_lua::SPAWNS` (`U+0001 s/<tag>`), so a restart still knows them. 256 a tag.
  - `nvf.world.alive(tag)`: how many of them are in the world, not deleted and not dead
    (`Game::is_dead`), counted when the view is made (`View::tagged`). `nil` until the
    server has counted a new tag. A `kill`'s victim carries the package's `tag`.
  - `nvf.world.despawn(tag)`: each is deleted as a script's MarkForDelete deletes
    (`World::set_deleted`, `marked_for_delete`), alive or dead; only references made at
    run time. The row goes.
  - `nvf.world.reset_cell(cell)` (`respawn::reset_cell`): the respawn clocks are scanned,
    then every object with a clock whose place is that cell is reset now, seen or not,
    whatever is left of its hours.
  - `p:reward(xp, caps)`: an `OnlineReward` with no quest, so the XP goes through the
    `xp_reward` hook onto the character and the caps are one operation (`online::progress`),
    as an event's reward.
- **`quest.luau`**: a quest is the character's variable `q.<id>` (`taken`, `done`; a kill
  quest's count in `q.<id>.n`) and a template: `fetch`, `deliver`, `kill`, `talk`. Its
  `offer` and `done` topics are gated on its state and conditions and start and pay it
  (the gate only reads; the listener checks again). Conditions are functions of the player
  (`quest.level`, `has`, `done`, `var`, `pair_var`, `night`, `all`, `any`...). A cooldown
  is a kept timer of the character, so a repeatable quest's wait outlasts a restart. The
  journal is a window (`/quests`): the Pip-Boy's quest list is the client's own and is
  not fed.
- **`farm.luau`**: a farm is a cell of the plugin, taken in turn (no instances: 22's
  phase I is not built). A run: the takers (the taker and its party's members in its
  cell, 4 at most), a tag of its own (`farm:<id>:<time>`, so an old count is never read
  for a new run), the tier by the highest level among them, 9 to 12 spawns. Closed: a
  `cell_enter` of anyone but a taker or an admin is answered by a teleport to the exit.
  Cleared when the tag's alive count, once seen above 0, is 0 (so a death by anything
  counts, not only a player's kill); each taker inside is then owed the reward
  (`farm_due`, the character's variable), paid at the board or by a topic. Closed (despawn,
  cell reset, a kept timer of rest) when all takers have left, at the limit, when all have
  died, or with nobody inside for `offline` seconds. The run's tag is in the store, so the
  first definition after a restart takes its animals away.
- **Defaults nobody confirmed** [design]: limit 30 min, rest 5 min, a player's own
  cooldown 60 min, a party of 4, 5 min with nobody inside. The creature Editor IDs in
  package.toml are examples [hypothesis: not checked against the data in this session].
- **Not done**: skill checks (`quest.skill_roll`: the view carries no actor values); the
  Pip-Boy's quest list; a way back into a farm for a taker who died; several parties in
  copies of one farm (instances). The package ships off: its topics, cells, markers and
  terminal are in no plugin yet.
- **Checked**: `cargo test -p nvf-lua` (18: `the_quest_module_s_quests`,
  `the_farm_module_s_farm` run the shipped files on the host: gates by level and state,
  kills counted, the reward once, the cooldown; a farm taken at its board, a stranger put
  out, the tag in a kill, cleared, closed after the takers left, the rest, the reward at
  the board, the limit) and clippy of `nvf-lua` and `nvforever`. Not checked live, and
  the server's side of the four actions is unrun: the batch's check needs a test farm
  (any interior of the plugin with markers) taken by a player, a second player walking
  in, the animals killed, the loot taken, the cell entered again after the rest (the
  bodies gone, the containers full), and a restart in the middle of a run.

### 26.206 Batch 26: the quests' plan on the server, Q1 to Q4 (2026-12-19, online/batch-26)

`online/p1-server` d9ce3d588 with `online/quest-module-0` c5eb3c38d merged (26.202 to
26.205; no conflicts), and three fixes the live check asked for. Protocol 208 and schema
16 as before: none of the merged files is the protocol's or the store's.

**Checked before the build**: clippy of `fnv-game`, `nvf-lua` and `nvforever` with
`-D warnings`; `cargo test -p nvf-lua` (18); `cargo test -p fnv-game --test integration
an_online_servers` (the gate's test lives there: the crate has no `dialogue` test target).
The engine's whole suite was not run (the owner's standing word).

**Live check** (a `--release` build; the server on a copy of the owner's server.toml with
the `quests` package switched on and a test package of commands; two windowed clients over
the agent bridge, netbots; four starts of the server, no panic, every exit normal):

- **Q1, variables: pass.** A command counting its uses in `p:vars()`, `p:vars("GSChet")`
  and `p:party_vars()`: 2, 20 and 200 after two uses; the same after a leave and a join;
  2 and 20 after a restart of the server, the party's scope empty again (26.202: a
  party's are dropped at the start, and so is the scope a character without a party has
  in their place). In a party of two each member's use moved one shared number (100, then
  200, read by both); after the party was left the scope was each one's own again.
- **Q2, a topic's gate: pass, with a fix.** The sample daily's topic `OnlineDailyAsk`
  (Chet), gated by two packages: listed while both say yes, and its choice told to both
  (`lua: Tester2 chose topic OnlineDailyAsk with GSChet`). Found: a gate turned false
  while the list was already on show left the topic there, and the server took its choice
  1.8 s later. Fixed (below); after the fix the choice is refused (`Choose(0) refused:
  the topic is no longer offered`) and nothing is told to the scripts.
- **Q3, kept timers: pass.** A character's timer of 240 s and a server's own of 200 s,
  the server stopped and started 40 s later with the player away: the server's own ran
  at its second with nobody on; the character's ran once when the player came back, 294 s
  after it was set.
- **Q4, quests: pass.** A fetch quest on the daily's two topics (`offer`, `done`): taken
  by the first topic, `/quests` shows it ready, the second topic listed only then, 3 items
  taken, 30 caps and 50 XP given (150 with the server's XP multiplier; the plugin's own
  result added its 10 caps and 25 XP), offered again after its cooldown of 120 s. A kill
  quest started by an admin's `/quest start`: two kills by a real client counted ("1 of
  2", then done), `/quest finish` gave 60 caps, 120 XP and 2 items, a second start
  refused ("You have done this quest"). Tagged spawns: `spawn` beside a player, `alive`
  2, then 0 after the kills, `despawn` "2 of 2 references taken away".
- **Q4, farms.** With the shipped example (no such cell, markers or forms): the package
  loads, `farm.define` takes the row, a take is answered at once and called off 20 s
  later ("none of its animals appeared (its forms and spawn markers?)", the taker told,
  its cooldown taken back), each refused action named in the log. With a test row on the
  arena plugin's cell and markers (after the spawn's fix): taken, the taker put inside,
  three animals at the marker; a stranger moved in was put out ("This place is closed");
  all killed: "cleared", `/farm collect` paid 100 caps and 150 XP once; after `/farm
  leave` the bodies went and the farm rested 30 s, then was free; a run left without
  clearing closed the same way with nothing owed; the server restarted in the middle of a
  run took the run's three references away at its start ("the run a restart cut short is
  closed").
- **The hook's 0.5 ms**: no cut in any run: 0 of about 1400 gate calls of the quests
  package and 500 of the test package with ten netbots on, and none while a release build
  was compiling beside the server (its frame's work 35 to 44 ms then).
- **Ten netbots and both clients** (12 players, nine bots logged in): 30 fps, the frame's
  work 12.0 ms (median of 83 s and of 119 s; 11.0 to 20.5; batch 25: 12.5), `lua_ms` at
  most 0.46.

**Fixed in the batch**:

- 26decbd8f: a topic a script shut leaves the list on show (`Game::drop_shut_choices`,
  called after each asking) and is refused when picked from a list not yet cleaned
  (`Game::choose`; with nothing else to choose the conversation ends). A topic opened
  since is in the next list built, not put into the one on show.
- 4533ee92f: `nvf.world.spawn` beside a reference, `lock` and `unlock` built their console
  line with `0x` before the reference's digits, which a console line does not resolve
  ("unresolved name: 0x13000B67"): a farm never got its animals. Lock and unlock had the
  same line before this batch.
- f191533c4: the package's example Editor IDs were guesses the server refused ("no form
  CrGeckoYoung"); they are names FalloutNV.esm has [observed: the file's EDID fields].

**Seen, not changed**:

- Right after a quest is taken by its `offer` topic the `done` topic is not in the list
  that follows even when the goal is already met; it is at the next talk.
- An actor's and a victim's `name` in a script is the base's Editor ID ("GSChet",
  "CrRadroach"), not the name players read (`GameData::name`); so it was for `kill`
  before this batch.
- A broken farm (wrong cell or markers) is "taken" for 20 s and then rests like one that
  was run; nothing checks a row's names when it is defined (a script cannot ask whether a
  form or reference exists).
- An admin who logs in inside a farm's cell stays there; whether a player who is no
  taker is put out at a login (no `cell_enter`) was not checked.
- Chet in the general store stood at another place in the clients' games than in the
  server's after the third start of the server (the server: (-70, 398); the clients: about
  (-890, 525), also after a rejoin), so the server refused the talk ("GSChetRef is 750
  units away, more than 600"); the check went on after his place was set by hand. None of
  the batch's files moves actors.
- A client's window ignored the first request to close once (30 s), and closed at the
  second. A client whose server stopped tries a new run with `--menu` and fails on its
  own arguments (`--agent-bridge`), then stays: the test kit's arguments, as before.
- One of ten netbots stayed "(not logged in)", as in batches 23 to 25.

**Not checked**: a farm of the owner's own plugin (its ESP is not made yet): the board
terminal and its window's buttons, the `offer` and `done` topics of a farm, several takers
of a party, a taker's death, the limit and the `offline` time, the tiers by level, and
`reset_cell` on a cell that has containers or items (the arena's reset "0 objects"); a
`deliver` and a `talk` quest; `quest.night` and the other conditions but the level and
"done before"; the cleaned list with several choices on show in a real client (the test
covers it; live the gated topic was the only choice); a script's `lock` and `unlock`
after their fix.

**The test build** is the `--release` build of f191533c4's code; the scripts folder of the
players' set gets the `quests` package as shipped (off).

### 26.207 Quests to start with: six that can be taken again (2026-12-19, online/quests-sample-0)

The owner (2026-12-19): "а ты сможешь сам несколько квестов циклических? по типу принести 10
шкур гекко. Пока я ферму делаю". The `quests` package (26.205) had example rows whose
topics were in no plugin. Now its rows are six quests of two people of Goodsprings, and a
script writes the plugin with their topics.

- **tools/online/make_quests_sample.py** writes `OnlineQuestsSample.esp` (one master,
  FalloutNV.esm; a QUST for the lines, 12 DIAL with one INFO each, two INFO added to the
  master's GREETING) and `quests-rows.toml`. It names two NPC_ records of the master
  (GSSunnySmiles 0x00104E84, GSEasyPete 0x00104C7F [observed: `fnvtool esm inventory`])
  and holds no game content; the lines are NVForever's own words. `--lang ru` writes the
  lines and the quests' names in Russian (the plugin's text in Windows-1251, which the
  loader takes for a plugin of mostly Cyrillic text, `fnv_esm::text_guess`).
  `fnvtool esm verify` reads it back byte for byte; `esm stats` agrees with its HEDR count.
- **The quests** (item and creature Editor IDs [observed: the same inventory]; the
  rewards and the waits are defaults nobody confirmed [design]):

  | id | Giver | Goal | Caps | XP | Again after |
  |---|---|---|---|---|---|
  | `gecko_hides` | Sunny Smiles | 10 x GeckoHide | 150 | 120 | 1 h |
  | `gecko_hunt` | Sunny Smiles | 8 geckos of any kind | 80 | 150 | 30 min |
  | `coyote_hunt` | Sunny Smiles | 6 coyotes (level 2) | 70 | 120 | 30 min |
  | `scrap_metal` | Easy Pete | 5 x SpareParts | 60 | 60 | 1 h |
  | `gecko_meat` | Easy Pete | 6 x NVGeckoMeat | 50 | 50 | 1 h |
  | `mantis_hunt` | Easy Pete | 6 mantises | 70 | 120 | 30 min |

- **A giver's greeting** of the plugin (its quest's priority 100) opens the conversation
  on the giver's topics, and **each topic's line offers them again** (TCLT), so one
  conversation hands in a quest and takes the next; the package's gates say which are
  listed (26.203). Seen live before that: after a topic's line only the goodbye was left.
- **`match`** (quest.luau): a kill quest counts any creature whose Editor ID has the part
  in it (lower case; a part or a list of parts, 3 letters at least). The placed and
  levelled forms of one kind are many (the master has about a hundred Editor IDs with
  "gecko"), and `target` names exact ones. `target` and `tag` stay.
- **package.toml** of the shipped package has the six rows in English (the script's own
  output); it is still `enabled = false`. The farm row is unchanged: a farm whose terminal
  is missing is only warned of, and the quests work.
- nvf-lua's test of the shipped package follows the new rows (the level, `match` over
  six Editor IDs, the hand-in at nine and at ten hides, both cooldowns): 18 of 18.

**Checked live** (the batch 26 kit: its server, f191533c4's `--release` program, the
package's scripts of this branch, one client; first the English plugin, then the Russian
one with `lang = "ru"`; cooldowns set to 90 s in the kit's copy):

- The server loads both and warns of nothing but the farm's board. The client fetched the
  plugin from the server at its log-in.
- Sunny Smiles: her greeting, then "Need any hides?" and the hunts. `gecko_hides` taken;
  with 9 hides its hand-in is not listed, with 10 it is; `took 10 x GeckoHide`, `reward
  for Tester1: 120 XP, 150 caps` (the kit's XP is times 3).
- Russian: the list reads "Гекко досаждают?", the corner says "Квест взят: Охота на
  гекко", then "Охота на гекко: 1 из 8" ... "выполнено, вернись за наградой" for kills of
  `VCrTier1GeckoSmall` (by `match`); at 4 of 8 the hand-in is not listed; handed in: 150
  XP, 80 caps; not offered 47 s later, offered again 118 s later (its 90 s).
- Easy Pete (outdoors, walking): his three offers; `scrap_metal` taken, 5 x SpareParts
  given by the console while the conversation was open: the hand-in was in the list after
  the next line; `took 5 x SpareParts`, 60 XP, 60 caps.
- No hook was cut and no package was turned off.

**Seen, not changed**: a character that had the old example's `gecko_hunt` done keeps it
done (the id is the same; `/quest reset gecko_hunt <player>` clears it; the shipped
package was never on, so only the test kit's characters have it). The saved world said
"made with another load order" and moved its plugins' indexes when the new plugin was put
in the middle of the list: add it at the end. Easy Pete walks: a player may have to
follow him. Five young geckos killed the kit's level 3 character in 3 s under the copy
of the owner's `npc-damage = 2`.

**Not checked**: `coyote_hunt`, `gecko_meat` and `mantis_hunt` to their end (their topics
were listed; the same code as the three that were run); a hunt's kills shared in a party;
a screenshot of the Russian list (the kit's window gave a 1 x 1 picture); the plugin on
the owner's own server and load order.

### 26.208 A job board and ten more repeatable jobs (2026-12-19, online/quest-cycle-0)

The owner's ask (2026-12-19): several repeatable quests "like bring 10 gecko hides",
while he builds the farm's cell. Two threads took it at once: 26.207 made six quests given
by two NPCs of a generated plugin; this one, merged on top of it, adds what needs no
plugin, and leaves out its own three jobs that 26.207 already has (gecko hides, scrap
metal, mantises). Scripts only: no engine change, no protocol change, no schema change.

- **A board** (`quest.board`, `quest.boards`): a window listing its quests, each with what
  it asks, what it pays and its state for the reader (free, taken with its count, done,
  waiting its cooldown, closed by a condition and why), with Take, Turn in and Drop. It
  opens at a placed terminal (`[config.boards.<key>] terminal`), by a topic of an NPC's
  dialogue (`topic`: the NPC is the board) or, with `jobs_command = true`, by `/jobs`
  anywhere. A quest is on a board by its row's `board`; 26.207's six have none and stay
  their NPCs'.
- **Ten jobs** in package.toml, all with a cooldown (1 to 3 h): fetch 8 Coyote Hide, 5
  Golden Gecko Hide (level 6), 5 Fire Gecko Hide (level 12), 6 Radscorpion Poison Gland
  (level 4), 5 Cazador Poison Gland (level 14), 10 Broc Flower, 10 Xander Root, 6
  Bighorner Meat (level 3); kill 10 ants (level 5), 6 night stalkers (level 12), a
  party's kills shared. The rewards are caps, XP and stimpaks [design: the owner has not
  seen the numbers].
- **A kill by the shown name** (`names`): beside `target` (Editor IDs) and 26.207's
  `match` (a part of the Editor ID), for where a part says too much: "ant" is in
  "mantis" and "giant". A cull lists shown names and every base shown so counts.
- **The Editor IDs and names** are FalloutNV.esm's [observed: `fnvtool esm inventory
  FalloutNV.esm` on the owner's install, 2026-12-19: GeckoGoldenHide, GeckoFireHide,
  NVCoyoteHide, RadscorpionPoisonGland, CazadorPoisonGland, BrocFlower, XanderRoot,
  BigHornerMeat, and the creatures' shown names].
- **The package ships off**, as 26.207 left it (its six quests need the plugin). Switched
  on without the plugin, the board's jobs work and the six quests' topics are never
  asked.
- **The owner's board** (2026-12-19, his words: the board is in MPJobBoard.esp, the
  command is not needed): the ten jobs are on one board, `terminal = "MPJobBoard"`, and
  `jobs_command = false` as shipped. [observed: the plugin read on his PC, 2026-12-19:
  one new reference MPJobBoard, base BulletinBoard03 of FalloutNV.esm, a static, in the
  exterior cell -17, 0 of WastelandNV; no terminal record.] A static cannot be used:
  the server names to the players' games only references whose base is a terminal
  (`scripting`'s "is no terminal" warning), and a game offers no prompt on a static. So
  the board works once its base is a terminal (the same model) or the engine learns to
  offer a named reference of any base: asked of the owner.
- **Not done**: words of the items in Russian.
- **Checked**: `cargo test -p nvf-lua` (19: the new `the_board_s_repeatable_jobs` on the
  shipped rows: 10 lines, a job above the level refused, taken, not turned in short,
  turned in (items taken, reward once), waiting, a cull counting two bases by name and not
  a queen, dropped, offered again after the hour; 26.207's tests unchanged) and clippy of
  `nvf-lua`. Not checked live: the batch's check is the board used, the coyote hides' job taken,
  coyotes killed and skinned, turned in; a cull's count with a real kill.

### 26.209 A farm under the sky: the owner's Danger Ranch (2026-12-19, online/farm-world-0)

The owner made the farm's place himself (MPFarm.esp) and it is not the one closed interior
cell 26.205 took: it is a worldspace, MPFarm02 "Danger Ranch", 12 x 12 exterior cells with
no Editor IDs [observed: the plugin read on his PC, 2026-12-19]. He asked for its missing
pieces to be put in through his editor; that was done the same day [observed, in the
editor's search after the save]: `MPFarm02Enter` (a heading marker on the road),
`MPFarm02Spawn01` to `06`, three empty footlockers `MPFarm02Loot01` to `03`, and a navmesh
for all 144 cells.

- **A farm's `world`** (farm.luau): in place of `cell`, a worldspace's Editor ID. A player
  is in the farm in any of its cells: the server says such a place as the cell's own
  Editor ID or "<worldspace> x,y" (`scripting::place_of`), so the farm takes the
  worldspace's name alone or followed by a space; `cells` lists cells of it that have a
  name of their own.
- **`nvf.world.reset_cell` takes a worldspace** (`scripting`, `respawn::reset_cell`): every
  cell of its grid. [hypothesis: a worldspace's persistent references are placed in its
  persistent cell, which is not in the grid, so one with a respawn clock would not be
  reset; the farm's containers are not persistent.]
- **One window at a board**: the farm's `board` is the job board's terminal (the owner
  has one board), and two packages' windows on one use would cover each other. main.luau
  gives the job board a "Farms" button (`quest.board_button`) that opens the farms listed
  there, and tells the farms not to open their own (`farm.share`).
- **The shipped row** is the owner's ranch (`world = "MPFarm02"`, its markers, `board =
  "MPJobBoardGS"`); `name_ru` is used with `lang = "ru"`. `exit = "MPFarm02Exit"` is a marker
  beside the board the owner placed the same evening [observed: the editor's search] (a
  teleport to the board's own reference would put the player inside it).
- **Loot**: `[farm]` in economy/loot.toml fills containers whose Editor ID begins with
  `MPFarm02Loot` (26.161): scrap, glue, tape, batteries, medicine, caps, now and then
  leather, raider or metal armour.
- **Read back from the plugins** (19:03 and 19:14 that day): the board's reference is now
  `MPJobBoardGS` on a terminal base (`MPJobBoardTerminal`, the bulletin board's model), so
  the board and the farm name that; the ranch has 144 navmeshes (11880 triangles) and the
  ten named references; the tiers' seven creature forms are CREA records of FalloutNV.esm
  (levels 4 to 18, none scaled to the player). Four of the markers were placed under the
  ground (the editor's drop took a lower surface) and were lifted to the land's height
  in the editor [observed: the inspector's fields; not read back from the file].
- **Not done**: the door in the ranch's tunnel leads nowhere (the script moves players); a way back
  in for a taker who died.
- **Checked**: `cargo test -p nvf-lua` (19; the farm's test runs the shipped row: the
  board's Farms button, places "MPFarm02 1,4", the worldspace's reset) and clippy of
  `nvf-lua` and `nvforever`. Nothing run live: the batch's check is the farm taken at the
  board, the move in, animals at the markers walking and attacking, a stranger put out, the
  footlockers filled and filled again after the run.

### 26.210 A player's kill dismembers (2026-12-19, online/dismember-online-0)

The owner, 2026-12-19: dismemberment is to be fixed. Online nothing a player killed lost a
part (26.122's check: fourteen kills with a Riot Shotgun and Bloody Mess, no "dismember:"
line on the server or a client). Server only in effect: no protocol change, no schema
change.

- **The cause** [observed: the code]. A hit that may take a part off is queued where the
  hit is applied (`nvf_play::combat::fly`, the blows: `dismember_check` on a hit that
  killed or landed on a corpse) and rolled by `dismember::resolve`. A player's hit on an
  NPC is not applied in the player's game (`hit_actor` hands it to the server and returns
  nothing, so nothing is queued there), and the server applied it in `remote_hits`, which
  queued nothing. Only an NPC's own kill of an NPC, made in the server's world, rolled.
  What comes after was there since co-op and is unchanged: the server's `Dismembered` goes
  out as `Effect::Dismember` (`server::replication::dismember_out`), each client records
  the part and draws it (`client::replication::dismember_in`, nvforever `dismember`).
- **The fix**: `remote_hits` queues the check for another game's hit that killed its
  target here or landed on its corpse (`remote_dismember_check`), with the weapon's On Hit,
  the overkill and the crippled part of the server's own reckoning of the hit, and the
  attacker's Bloody Mess as `resolve` reads it. A critical kill goes through `crit_gib`
  as a shot of the server's own does.
- **What the hit does not bring** [design]: a relayed hit names its location
  (`GetHitLocation`'s number), not the part's index, the point or the way. The part is the
  target's first part at that location that can go (else the first there); the point is
  the middle of that part's posed segments on the server (`ActorParts`); the way is from
  the attacker's stand-in to it. A blast's hit (location -1, with the place it went off)
  takes the posed part nearest to the blast, the way from the blast; the server's own
  blasts take the part a ray from the blast meets, which this does not look for. A blast
  with no source weapon rolls none, as on the server. A target with no posed parts on the
  server (not drawn there) rolls none.
- **Players** are not dismembered, as before: a hit on a stand-in kills nobody here (its
  death is `online::life`'s), so no check is made.

**Checked**: clippy of `nvf-play`. **Not checked** (the batch's live check): a kill with a
shotgun and Bloody Mess by a real client (the server's "dismember:" line, "the guests see
it too", the part gone on both clients' screens); a shot on a corpse; a launcher's blast;
whether the gore is thrown the right way from the reckoned point; Bloody Mess read off a
stand-in (`has_bloody_mess` reads the actor value on the server's actor).

### 26.211 A far NPC killed falls: the ground under it is loaded for its ragdoll (2026-12-19, claude/project-thread-7nvr6y)

**The owner's report**: "если нпс достаточно далеко и ты его убил, физики будто нет, он
зависает в воздухе".

**The cause** (read in the code, not reproduced live): a client keeps the collision of
the 3x3 exterior squares round its player (`nvf_play::phys::cells::RADIUS` 1) and draws
the actors of 5x5. `deaths.rs` drops a killed actor as a ragdoll only where the ground is
loaded (`PhysState::ready_at`); further off (from 4096 units, a square's side, to 8192,
by where the player stands in its square) it was shown dead without one: its death pose,
or its last pose frozen and turned on its back about its feet, until the player came
within the 3x3. The server has no part in it: the fall is each client's own.

**The fix** (client and single player; `ragdoll.rs`, `deaths.rs`, `nvf-play` `phys.rs`
and `phys/cells.rs`): a body killed in sight where no ground is loaded keeps its pose
(`Corpse::far`) while `ragdoll::hold_ground` asks for the one square under it
(`PhysState::held_squares`, `cells::hold`: that square alone, no ring), and
`ragdoll::start` drops it there once the square is in. The square is let go when the body
lies (`FAR_HOLD` 20 s at most, `FAR_SQUARES` 4 at once); a square not in within
`FAR_WAIT` 4 s leaves the body shown as before. The server (`PhysState::round_others`)
holds nothing: nobody sees its bodies, and its outer squares' fights would load cells
for nothing. No protocol change.

**Checked**: clippy for nvf-play and nvforever; the unit test
`a_held_square_is_loaded_and_kept_alone` is written, not run. **For the batch's live
check**: kill an NPC 100 m and more away (a scoped rifle from a hill at Goodsprings):
the client's log says `killed where no ground is loaded` and the body falls within a
second; the same on a slope; walk up to it: it lies where it fell. Not looked at: how
long the standing pose shows before the fall on a slow disk, and two clients seeing the
same far body (each has its own fall, as for any body the server has no ragdoll of).

### 26.212 Fast travel is an admin's; the players travel between the server's travel points (2026-12-19, online/travel-points-0)

The owner (2026-12-19): players have no fast travel, only admins; every place is open on
the map from the start; a player travels at the terminals of his `FastTravelPoints.esp`:
activated, one opens the map, which shows only the other such points.

- **No fast travel from the World Map for a player** (`nvf_play::pipboy::data::travel`):
  on a server (`online::settings::role`) a click on a marker, or a Friends row, is answered
  with NVForever's own words (`NO_TRAVEL`) to a player who is no admin; an admin travels
  as before, to any place (found or not). The server holds it too (`passages::way`'s
  `travels`, from `roles::is_admin`): a jump to a map marker or to another player is a way
  only for an admin, so a changed game is pulled back as for any place it cannot reach.
- **Every place on the map** (`data::known`): on a server a marker is drawn as found from
  the start, on the World and Local Maps, but those "Show All" leaves out and those not
  there. Finding one still says so and gives its XP.
- **A travel point** (`server::travel_points`): every placed reference whose Editor ID (or
  its base's) starts with `MPFastTravelPoint`, by Editor ID; its name is the rest
  (`MPFastTravelPointGoodSprings`: "Good Springs"). The owner's plugin has four, all
  outdoors in the Mojave [observed: its records]: Primm, Novac, Freeside, GoodSprings.
- **Protocol 209**: `repl::Term::Points` (the server's points and their names, to each
  game once it is in the world) and `repl::Term::Travel` (a player's ask: from which
  point, to which).
- **In the player's game**: a point's terminal, activated, opens no screen
  (`nvf_play::terminal`): the Pip-Boy comes up on the World Map with the other points
  alone as its markers (`travel::points_map`, the settlement's icon), until it is put
  away. A click on one asks the travel question; Yes is told to the server. A point
  indoors is not drawn (the World Map is of the worldspaces).
- **The server makes the trip**: from a living player within reach of the point it names
  as its own (`terminals::out_of_reach`), not hunted, to another point; else a notice in
  the player's language (`travel.*` in `server/lang`). It tells the game to go
  (`Life::SpawnAt`, as an admin's `tp`) and the authority expects it there.
- **Where a trip arrives**: at the point's linked reference when the plugin gives one
  (`XLKR`), else 90 units before the terminal's screen, facing it [observed: batch 27's
  live check, the screen of the owner's terminals (base 0x000EAC00) faces the model's +X;
  the first guess, -Y, landed a player beside and behind a wall-mounted one, §26.213].

Checked: clippy of nvf-net, nvf-play and nvforever; the unit tests of `travel_points`,
`passages` and nvf-net (the golden packets written again for 209). **Not checked** (the
batch's live check): the map at a terminal and a trip in a real game, where a trip lands
at each of the four points, an admin's fast travel, a player's refusal, the notices.

### 26.213 Batch 27: repeatable quests, the job board, the ranch, dismemberment, far bodies, travel points (2026-12-19, online/batch-27)

`online/p1-server` cd7736192 with six branches merged: `online/quests-sample-0` (26.207),
`online/quest-cycle-0` (26.208), `online/farm-world-0` (26.209), `online/dismember-online-0`
(26.210), `claude/project-thread-7nvr6y` (26.211) and `claude/project-thread-geg1mq`
(26.212). Only this file conflicted (the notes' numbers, given again here; the code's
comments follow). **Protocol 209** (26.212's): a server and games of batches 25 and 26 do
not meet these. Schema 16, unchanged.

**Checked before the build**: clippy of `nvf-lua`, `nvf-net`, `nvf-play` and `nvforever`
with `-D warnings`; the tests of `nvf-net` (117) and `nvf-lua` (19); after the fixes the
unit tests of `travel_points`, `passages` and `authority` (13). The engine's whole suite was
not run (the owner's standing word).

**Live check** (a `release-quick` build; the server on a copy of the owner's server.toml
with `OnlineQuestsSample.esp`, `MPJobBoard.esp`, `MPFarm.esp` and `FastTravelPoints.esp`
in its plugins and the `quests` package switched on; two windowed clients over the agent
bridge):

- **26.207, quests of two NPCs: pass.** Sunny Smiles: the hides and the hunt taken in one
  conversation; eight geckos counted one by one, the hand-ins listed only when met, 10
  hides taken, 120 XP and 150 caps, then 150 XP and 80 caps; both offered again after the
  kit's short cooldown. Easy Pete, the second player: his three offers, the scrap metal
  taken and handed in within one conversation.
- **26.208, the job board: pass.** The board's reference opens the window; the coyote hides
  taken, 8 turned in (80 XP, 120 caps), then waiting its cooldown. The hides came from the
  console, not from skinned coyotes.
- **26.209, the ranch: pass.** Taken by the board's Farms button, the taker put on the road
  with 12 animals of the first tier, which attacked; cleared in about a minute; a player
  who is no taker and no admin was put out; a footlocker held the `[farm]` preset's
  things; `/farm leave` took the 12 bodies away, reset the world's 144 cells and filled the
  opened footlocker again; the board paid 150 XP and 100 caps once.
- **26.210, dismemberment: pass.** A Riot Shotgun's kills and a Grenade Rifle's blast (four
  geckos, one severed and three exploded): the server's "dismember:" line and "the guests
  see it too" for each, the gore in both clients' logs, the head gone on both screens.
- **26.211, a far body: pass, by the log.** A bighorner killed 4640 units away (twice)
  and a settler: `killed where no ground is loaded: the square under it is asked for`; the
  bighorner lay at rest on the ground 6 to 7 s later. At that distance the screenshots
  are too small to judge the fall by eye.
- **26.212, travel points: pass, with two fixes.** The terminal opens the map with the
  other points alone; trips Good Springs to Freeside and Good Springs to Primm asked,
  answered and made; after the fix the player stands before the screen at all four. A
  player's click on a marker of the whole map is refused in the game's own words, and a
  game that asked anyway was pulled back by the server; every marker is on the map from
  the start; an admin travelled to Hidden Valley.

**Fixed in the batch**:

- 146783529: a trip landed beside and behind a wall-mounted terminal: the screen faces the
  model's +X, not -Y (26.212's last point).
- 146783529 and bddc26593: the client's admin word (the World Map's travel, the settings
  rows) came from the admin modes' message alone, which stays as last heard: a player whose
  role was taken away was still asked the travel question (the server refused the trip),
  and one just made an admin was not. It is the server's game-master role now.

After the second one, on the `--release` build: a plain player made an admin while in the
world is asked the travel question; the role taken away, the same marker answers with the
refusal's words.

**Seen, not changed**:

- A quest's giver can be dead: Sunny Smiles was after the gecko fights in her saloon, and
  Easy Pete was on the kit's saved world (who killed them was not looked at). Their quests
  cannot be taken or handed in until the world's respawn; `respawn now <ref>` brings one
  back. The first client did not list Sunny, back alive, until it left the saloon and came
  in again; the second did at once.
- An admin is never put out of the ranch (26.205's rule), and a player whose admin role is
  taken away while inside stays there until the next change of cell.
- The travel map opens centred on the player, zoomed in: a far point is off the picture
  until the map is dragged or zoomed out.

**Not checked**: the ranch taken by a party; a taker's death; the tiers above the first;
the quests and jobs not named above; a cull by shown name with a real kill; a trip refused
while hunted; two clients looking at one far body; netbots' load on this build.

**The test build** is the `--release` build of bddc26593's code. The `quests` package is
shipped off, and the owner's server.toml is as he left it: the four plugins above are not in
its `plugins`.

### 26.214 The quests in a player's hands: long windows, E on a quest giver, Goodbye, the scripts' time (2026-12-20, claude/project-thread-6r9mak)

The owner put batch 27's quests on a remote server: the job board did not open and the
quest givers had nothing to say. Batch 27's check had opened the talks through the agent
bridge and the board in English only. Four faults:

- **A window longer than one item was lost.** The reliable queue cuts an item at 1100 bytes
  (`rel::ITEM_MAX`) and a cut window does not parse, so the player's game dropped it without a
  word: ten jobs in Russian. `repl::pack_window_items` sends a long window in parts, in order
  in its lane, and `repl::WindowParts` puts them together. Protocol 210. The scripts' and the
  factions' windows both go this way.
- **E did nothing on a quest giver.** The crosshair offered a talk only where a guest's own
  lines are (trade, games, doctors). It offers one too where the server runs the talk
  (`Game::talks_on_server`).
- **No way out of the talk.** The givers' greeting lists its topics and no Goodbye, and Tab
  is refused at a line's own list. The server adds Goodbye to such a list, and Tab leaves a
  server's talk at any list.
- **The scripts' time limit counted the clock.** A call of under 1 ms of work was cut when the
  machine held the thread (66 and 77 ms on the clock, 0 ms of the processor's, while another
  build ran), and three cuts turn a package off. A call is cut once past its limit on the
  clock and on the processor's time (`GetThreadTimes`, steps of about 16 ms; elsewhere than
  Windows the clock alone). The defaults are `lua-call-ms` 50 and `lua-hook-ms` 5. A call past
  its limit on the clock is logged with both times.

**Seen** (a server and one client on this PC, E through the bridge's key, the board's
buttons by a real click): the board opens in Russian and in English; a job taken there and
turned in pays; Easy Pete and Sunny Smiles offer their topics by E; Pete's scrap quest taken
and handed in; Goodbye listed and Tab leaves (Sunny); calls of 66 and 77 ms not cut.

**Seen, not changed**: Cyrillic shows as Latin letters with accents where the game's own
fonts have no Cyrillic, so the pack for the owner's server is in English; a long job line
runs past the window's edge; the board's prompt says "Locked (Very Easy)".

**Not checked**: the faction window past one item; two players at the board at once; the
owner's remote server.

### 26.215 Quests paid for what is brought; what the owner's first evening showed (2026-12-20)

Branch `claude/project-thread-6r9mak`; scripts and the sample plugin only, no build needed
(protocol 210). The owner's client log of two sessions on the owner's server showed:

- **The givers went silent.** With all of a giver's quests taken or waiting no topic was let
  through, and a greeting with no topic after it ends the conversation: Sunny and Pete spoke
  a line and closed about 5 s later, time after time [observed]. Each giver has one more topic
  now (`MPQSunnyStatus`, `MPQPeteStatus`, `[config.givers.*]`), listed once one of its
  quests is taken or waiting: how each stands, as a notice and a chat line.
- **The farm refused for an hour after a death.** The cooldown was set on taking it, so a
  player who fell inside (9 s and 11 s after coming in [observed]) was refused some fifteen
  times while the row said the farm was free. It is set on clearing now; a lost farm costs
  its own rest (5 min), and the row tells the reader's own wait.
- **The farm was too strong**: 9 to 12 animals at once, giant mantises (92 a hit) at level 1,
  cazadores at 16; the owner's server also has `npc-damage = 2`, so a full-grown gecko (30 in
  its record) killed a level 3 character with three bites in 1.3 s [observed]. The
  owner keeps the server hard but by level (2026-12-20): 5 to 7 at level 1 (geckos and
  coyotes only), 6 to 8 at 8 (mantises among them), 7 to 9 at 16 (cazadores among them), the
  small forms of each kind. What a player who falls carried stays on the ranch: the bag
  outlives the farm's reset [observed], to be fetched by taking the farm again within
  `dropped-minutes`. A run draws one pack of its tier
  (`packs`): geckos and coyotes together killed each other in half a minute [observed]. A tier
  may say its own `animals`.

The owner's decision the same night: a quest is paid for what the player brings, not for
kills. The five quests of kills are `fetch` ones now, for what the creature drops
(FalloutNV.esm's death lists [observed: `fnvtool esm decode`]): gecko eggs, coyote meat,
mantis forelegs, ant meat, night stalker blood. Their ids stay, so a quest already taken
goes on under its new goal. The `kill` kind stays in quest.luau for a server that wants it.

A `fetch` quest tells its progress as a kill one did: what a player holds is looked at every
4 s (there is no event for an item), and the last notice says whom to take it to. The board
opens again after a press, and its lines are short enough for the window (62 letters, a test
checks the shipped jobs).

### 26.216 A new character's menus are not hidden under the syncing screen (2026-12-20, online/creator-cover-0)

The owner, 2026-12-20, after wiping the netcup server's database: the join stood at "Getting
your character" (28 %) forever. His client's log [observed]: logged in as a new account, "the
server keeps no character for this account: one is made first", the creator opened in its
studio and the race menu was built. So the join was not stuck: it was waiting for him to make
a character in menus he could not see.

Cause: the syncing screen (`nvf-play` `online/sync_screen.rs`, z 150) draws over the tile
menus (z 60) and the creator. Before §26.176 its give-up clock ran during the log-in and the
character's making, so the screen came down after `GIVE_UP` and the menus showed; §26.176
stopped the clock while the join's own steps run (Joining not Playing), so for a new character
it never came down. Every player on a fresh server (or a new account) met this; a player with
a kept character never sees the menus, which is why it showed only after the wipe.

Fix: `client::syncing::syncing` keeps the screen down while the character is being made
(`Kept::to_make`); `join_flow` puts it up again once the server took the character (Covered),
for "Finding your place" and the trip. The log-in form keeps the screen's background under it
as before (§26.102). Client only, no protocol change. Seen live in batch 28 (§26.217).

### 26.217 Batch 28: the quests in a player's hands, the creator under the syncing screen (2026-12-21, online/batch-28)

`online/p1-server` 19c2ab6e1 with two branches merged: `claude/project-thread-6r9mak`
(26.214 and 26.215, PR 21; the remote server already ran its build eb7b00c5b) and
`online/creator-cover-0` (26.216, PR 22; its note was 26.214 on its branch). Only this file
conflicted. **Protocol 210**, schema 16: games of this batch and the build eb7b00c5b meet.

**Checked before the build**: clippy of `nvf-lua`, `nvf-net`, `nvf-play`, `nvforever`,
`fnv-game` and `nvf-online-launcher` with `-D warnings`. No test suite was run on the merge
(the owner's standing word).

**Live check** (the `--release` build of e88c40f15; the server on a copy of the owner's
server.toml with the quests' plugins and package on; one windowed client at a time over the
agent bridge, then ten netbots):

- **26.216, a new character: pass.** A new account on a server that keeps no character for
  it: the syncing screen went down as the creator opened, the creator and the chargen menus
  were gone through, the server took the character, the screen came up again and down 5 s
  later in the world.
- **26.214, the board: pass.** E on it opens the window with its ten jobs (in English); the
  coyote hides taken, brought and turned in, 120 caps and 80 XP.
- **26.214 and 26.215, the givers: pass.** Sunny Smiles by E: her offers, the topic on how
  the quests stand and a goodbye; the gecko hides taken and handed in within one
  conversation; Tab leaves. Easy Pete by E: the same list.
- **Ten netbots for 60 s** beside the client: all joined, the server at 30 frames a second.

**Seen, not changed**: a farm's geckos left on the saved world followed the player to Good
Springs and into the saloon, and killed the tester in the middle of a talk (the talk ended
as it should).

**Not checked**: the ranch by level and a death on it (26.215's own check stands); two
players at the board at once; the launcher's error after 20 s of silence; a game closed
while its character is made and back within seconds, which stood at 76 % once on 2026-12-20
(its cause not looked at).

### 26.218 The server's quests in the Pip-Boy (2026-12-21, online/pipboy-quests-0)

The owner (2026-12-21): "а можно как то что бы квесты в пипбое отоброжались?". The quests of
the `quests` package (26.205, 26.207, 26.208) were seen only in its `/quests` window: the
Pip-Boy's list is the client's own `Game::quests`, fed by quest records, and 26.205 left it
"not fed". Now the server sends each player its quests, and the Pip-Boy lists them with the
game's own. Branch `online/pipboy-quests-0`, on top of `claude/project-thread-6r9mak`
(26.214, 26.215: it changes the same quest.luau and nvf-lua); its note was 26.216 there.

- **The wire** (nvf-net `repl`): `Window::Journal(Vec<JournalEntry>)`, a fourth message of
  the script windows' kind (`kind::WINDOW`, sub 4), server to client: the player's whole list
  each time (an id, a name, a text, running/completed/failed, up to 8 objectives with done or
  not; up to 48 quests). It goes in parts when long (`pack_window_items`, 26.214); the packer
  leaves out the quests past a window's whole (32 KB) so the parts always come together.
  **No protocol change** [design]: a game of 210 that hears sub 4 finds no window in it and
  drops it, and nothing goes the other way, so `VERSION` stays 210.
- **The scripts' side** (nvf-lua): `p:journal(list)`, no permission needed (as `p:window`);
  the host checks the list (an id of 1 to 64, a known state, 8 objectives, 48 quests) and an
  error is the script's, logged. `Action::Journal` → `server::scripting` sends it to that
  player's session only.
- **quest.luau**: `quest.pipboy(p)` makes the list: a taken quest is running with one
  objective, its goal and count ("kill 6 x coyote (1 of 6)", "5 x Gecko Egg (2 of 5)"), done
  once met, then a second one, "Go back for your reward" (with the giver or board, when the
  row names one); a quest turned in (done once, or waiting for its cooldown) is completed. The
  text over the objectives says where it is turned in. Every 2 s each player in the world is
  sent its list when it differs from the last one sent (a string of it is kept by character),
  and once more after a `player_ready` (a log-in). Other modules add their own
  (`quest.pipboy_part(fn)`): `farm.pipboy` lists the run a player is in ("Clear the farm of its
  animals (7)", then the reward) or a farm's reward owed. Words in English and Russian.
- **The client** (nvf-play `online::journal::ServerJournal`, nvforever
  `client::script_windows`): the list as heard, emptied when the server is not heard. Each id
  heard is given a FormID of its own from `0xFF7F0000` on, kept while the game runs, so the
  same quest keeps its place, its "seen" order and the active mark when the list changes. The
  DATA page (`pipboy::data`) adds them to its quest list (`lists`, `track`), names them
  (`quest_name`) and shows their text and objectives on the right (`journal_rows`: the text
  with no box, then each objective with its box, filled when done), in the page's order
  (running before done, newest first) and under the player's tweak that hides completed
  quests. Picking one as active marks it on the page but does not hand its FormID to the game's
  scripts (`rt.game.ui.active_quest`), which know no such quest.
- **Not done** [design]: no map marker or compass target for a server quest (the package
  knows no place but the giver's Editor ID), no "Quest added"/"Completed" banner of the HUD
  (the package's own notices tell it), no failed state from the package yet (a farm lost is
  just gone from the list).
- **Checked**: nvf-net `repl` tests (a journal round-trips, in parts, and one past the whole
  keeps what fits: 23 of 23), nvf-lua 21 of 21 (new: `the_quests_are_in_the_pipboy`: an empty
  list once in the world, nothing while unchanged, the hunt running 0 of 6, 1 of 6, 6 of 6 with
  "Go back", completed after the hand-in, sent again after `player_ready`, a bad state
  refused), nvf-play's `online::journal` and `pipboy::data` tests (121 of 121; new: a quest keeps its FormID through changes),
  clippy of nvf-net, nvf-lua, nvf-play and nvforever. Seen live in batch 29 (26.219), which also took the square off the
  text's row.

### 26.219 Batch 29: the server's quests in the Pip-Boy (2026-12-21, online/batch-29)

`online/p1-server` 268f5e431 with one branch merged: `online/pipboy-quests-0` (26.218, PR 23;
no other pull request was open). Only this file conflicted. **Protocol 210**, schema 16: games
of this batch and of e88c40f15 meet; an older game drops the list it does not know. The page
needs the server's new `scripts/quests` files as well as the new build, and those files need the
new build (`p:journal`).

**Two faults found live and fixed here** (23747cd22):

- The text over the objectives ("Turned in at: Job board") had an empty square, as if it were an
  objective: the page drawn from the menu's file (`tiles::map_menu`) wrote `_ShowEmptyMarker`
  for every row of the right pane. It is now written for an objective still to do only
  (`RowShown::empty`).
- "5 x SpareParts": the six quests of Sunny Smiles and Easy Pete named no item, so the Editor
  ID was shown. They have `item_name` and `item_name_ru` now.

**Checked before the build**: clippy of `nvf-lua`, `nvf-net`, `nvf-play` and `nvforever` with
`-D warnings`. No test suite was run on the merge (the owner's standing word).

**Live check** (`--release`; the server on a copy of the owner's server.toml with the quests on,
one windowed client over the agent bridge). The board's part ran on the merge 717cf7234, before
the two fixes; Pete's part on 23747cd22:

- **A job of the board: pass.** Coyote hides taken by E at the board: DATA > Quests lists it,
  "8 x hide (3 of 8)", then 8 of 8 with "Go back for your reward" while the page stays open;
  turned in at the board (120 caps, the XP), it is dimmed under the running ones, its objective
  filled.
- **A giver's quest: pass.** Scrap for Pete, taken in an earlier session and still listed after
  the server's restart: "5 x scrap metal (0 of 5)", 5 of 5, handed in to Easy Pete by E, then
  completed on the page.
- **Ten netbots for 75 s** beside the client: all joined; the server held 29 to 30 frames a
  second in the samples read, but for one of 19.

**Seen, not changed**: "Show Location" is offered for a server's quest and opens the World Map
with nothing marked (26.218: no marker for these quests).

**Not checked**: the farm's entry in the list, the Russian words on the page, two players with
quests at once.

### 26.220 NPCs that come back after a respawn are dressed again (2026-12-21, claude/project-thread-qhz97t)

The owner's report (2026-12-21): NPCs came back from a respawn naked, though their
clothes were listed when they were looted. [hypothesis, read in the code, not reproduced
live]

**Cause.** A player's game keeps the server's contents of each container and body near it
(§26.65, `Stashes::server_view`) and every half second puts them in its world in place of
its own roll (`client::stash::mirror`). The server tells only bodies (dead placed actors,
`glance_server`), so once a looted NPC came back the view of its looted body never changed
again: the living actor's inventory was held to the emptied body's, and what it wore went
(`held_as` keeps a worn stack only as far as the server's counts go). Killed again, its new
body was told and the loot listed its clothes. A second, smaller gap: the host's Look that
came with the respawn could be overwritten by this game's own roll when the actor was made
anew here (`Game::came_back_on_host`), and the server does not send an unchanged Look again.

**Fix.** Client: `respawned_npcs` drops the server's view of the body (its pages, its
mirror) for each actor that came back, and dresses the actor made anew by the host's last
Look heard while it was alive (`Repl::alive_worn`, kept from each Look not heard as a
body's; `World::wear_as`). Server: `glance_server` forgets as told a body that lives
again, so its next body is told again even with the same contents. No protocol change.

**Live check (batch):** kill a placed NPC near two players, loot its clothes, bring it back
(`respawn now <ref>`), see it dressed on both games, as the server's `players`/loot lists
it; kill it again, open it: its contents as the server's. Log: `came back: the server's
view of its body is dropped here`, `dressed as in the host's game`.

### 26.221 Loot and barter: no "taken by another player" for the player's own moves, no items back after Take All (2026-12-21, claude/project-thread-8sxnu5)

The owner, 2026-12-21: while trading or looting, items often show up late and "taken by
another player" (and others) spam the screen. His client's logs of that day [observed]:

- *Take All before the open's view.* Quick Loot opened a Footlocker and took everything
  within ~100 ms, before the server's view of the open came. That view (4 stacks, read
  before the takes) then replaced the container: the items stood in the list again. The next
  view (0 stacks, after the takes) took them out, and since the list "had" them again,
  every one was told as "... was taken by another player" (4 lines for 4 own takes). A
  single take of Dirty Water out of a First Aid Box did the same.
- *Barter.* The merchant's view after the trade came a frame before the trade's own answer
  (`Trade::Done`), so the goods the player had just bought were told as "... was bought by
  another player" (Super Stimpak, Sawed-Off Shotgun, 10mm Pistol, 12 Gauge Round...).
- Each line stands 2 s in the corner messages' queue, so with several of them the player's
  real notes ("Med-X added", "4 items added") came up 10-15 s late: the "big delay".

Fix:

- The server tells, before each view's units and pages, the last of that player's
  `Stash::Take`/`Put` serials it made or refused when it read the contents (`Stash::Seen`,
  `Stashes::moves_seen` by session; protocol 211). The client keeps its own moves told and
  not yet seen (`Stashes::in_flight`) on top of an older view: what it took is not listed
  again, what it put in stays, and neither is taken for another player's. A view with no
  `Seen` (never from a server of 211) ends them as before.
- While a barter of the player's own waits for its answer (`OnlineTrade::barter_waiting`),
  the merchant's view tells nothing as bought by another player.
- What another player did take is told once a view: "X was taken by another player", or
  "X and 2 more were taken by another player" [design: NVForever's own words].

Not changed: a take refused because the server still held the body alive ("That cannot be
taken" on a coyote just killed, then fine when opened again) is a separate case, not looked
at here. Clippy only (batch testing); live check in its batch: Take All from a container and a
body right after opening, a barter buy and sell, and two players at one container (the real
"taken by another player" still shows, once).

### 26.222 The server moves a player back less readily (2026-12-21, claude/project-thread-1s2twx)

The owner, 2026-12-21: "the server's *moved back* should have a bigger threshold". A pull back
(`authority::pull_backs`, P8) puts a player whose moves the server refuses back where it last
moved right, with the notice "The server moved you back". Its thresholds were tight enough
for an honest player to meet them [hypothesis: from the numbers, not a log]: a refusal of
0.75 s on end was enough (one lag spike's), states that arrive bunched after such a spike
carry a run's distance in almost no time and had only 50 units of slack over `MAX_SPEED`,
and a corner or a slope's edge brushed at a run within 16 units of the move's end counted
as a wall gone through.

Now (server only, `online/server/authority.rs`, no protocol change):

| Number | Was | Now |
| --- | --- | --- |
| `PULL_AFTER` (moves refused on end before a pull back; also before a refused change of place is put back) | 0.75 s | 2 s |
| `PULL_EVERY` (at most one pull back in) | 2 s | 4 s |
| `SPEED_SLACK` (units a sample may be beyond `MAX_SPEED` × its time) | 50 | 200 |
| `WALL_SLACK` (a wall this close to the move's end is the one stood against) | 16 | 40 |

A refused move still leaves the player's actor on the server where it last was right (its
hits and reach judged from there), so a cheat gains no more than before: it is only shown
back on its own screen later. The rise and hang checks are unchanged. Unit tests in
`authority.rs` updated (a bunched sample taken, no pull back after 1.4 s). Not live-checked
yet; waits for a batch.

### 26.223 Combat made simple: hurt, then 30 seconds without doors, and a red COMBAT box (2026-12-21, claude/project-thread-2wycqj)

The owner, 2026-12-21: "there is a bug, an endless combat; I would make it simpler: took
damage, 30 seconds you cannot go into cells; and some indicator of combat mode, top right,
red". Its note was 26.220 on its branch.

**Why it was endless** [observed in the code]: the server's travel points (26.212) and the
bank's `no-combat` asked `Awareness::hunted`, whether any NPC in combat still had the
player as its target or an alarm's owner. An NPC that lost the player but stayed in combat
(far off, unable to reach it, still searching) kept that true without end.

**The rule now** (`nvf_play::online::combat_lock`, the player's game; `online::server::combat_lock`,
the server's): a player is in combat for 30 seconds after the last hit that took health
(an NPC's or another player's, as the server sends it to that player). Each hit starts the
30 again; nothing else holds it. A hit effect's drain (a poison's tick) does not count, nor
a hit on a god. Dying (the player's game) or being sent elsewhere by the server (a respawn,
`life::expect`) ends it; so does leaving the server.

- **Doors**: while it lasts, E on a door to another place says "You cannot go through doors
  in combat (n s)" in the corner and does nothing (`activate`). The server keeps its own
  count from the same hits and, while it lasts, no door is a way there for that player
  (`judge_place`'s `passable`): a trip a game made anyway is refused and the player put back.
  Doors inside one place (no teleport) are not touched.
- **Travel points and the bank's `no-combat`**: the same 30-second rule instead of
  `hunted`. The banker's own fight (`banker_check`) and the offline body's (26.132) are as
  they were.
- **The indicator**: a red box at the HUD's top right (40 in, 30 down, over the crippled
  limb's picture), "COMBAT" and the whole seconds left, shown with the HUD. Words from the
  lang files (ru "БОЙ"), English when the install's font has no letters for them.

Only the one being hurt is held, as the owner worded it: the one who shoots is not.
No protocol change (both sides count from the hit message they already have), no schema
change. Log: `combat lock: ...`.

**Checked**: clippy of `nvf-play` and `nvforever` (`--release --all-targets -D warnings`).
Batch check: take a hit from an NPC, see the red box count from 30, E on a load door is
refused with the line; after 30 s without hits the box goes and the door works; a travel
point and a bank terminal work 30 s after the last hit even with the NPC still hostile
nearby; a respawn clears the box.

### 26.224 Batch 30: dressed NPCs, loot and barter without the spam, a looser pull back, 30 s of combat (2026-12-21, online/batch-30)

`online/p1-server` 3d260aff1 with four branches merged: `claude/project-thread-qhz97t` (26.220,
PR 24), `claude/project-thread-8sxnu5` (26.221, PR 25), `claude/project-thread-1s2twx` (26.222,
PR 26) and `claude/project-thread-2wycqj` (26.223, PR 27); their notes were 26.218, 26.218,
26.219 and 26.220 on their branches. Only this file conflicted. **Protocol 211** (PR 25's
`Stash::Seen`): the server and every player update together. Schema 16.

**Two faults found live and fixed here** (7c4b4f8c1, 26.223):

- A load door locked in the data (the Prospector Saloon's, opened for players by the server's
  `unlock = doors`) is prompted as Locked, not as Travel, so the client's check let the player
  through in combat; the server then moved it back ("there is no way there"). The client now
  asks whether the reference teleports.
- A god's game showed COMBAT: the server still tells a god the hits it takes, though it holds no
  combat for it. The client leaves those out as well.

**Checked before the build**: clippy of `nvf-net`, `nvf-play` and `nvforever` with
`-D warnings`. No test suite was run on the merge (the owner's standing word).

**Live check** (`--release`; the server on a copy of the owner's server.toml, two windowed
clients over the agent bridge). The merge's build first, then 7c4b4f8c1 for the combat again:

- **26.223, combat: pass.** A radroach's bite: the red "COMBAT 30" box counts down at the top
  right; a death ends it. E on the saloon's door in combat: refused, "in combat for 29 s more"
  (7c4b4f8c1); the same door 30 s after the last hit: through. With godmode the bites draw no box.
  Before the fix the client went through and the server moved it back, so the server's half held.
- **26.220, an NPC back from a respawn: pass.** Easy Pete killed (`run EasyPeteRef.Kill`), his
  outfit and hat taken, `respawn now EasyPeteRef`: both games logged `came back: the server's
  view of its body is dropped here` and `dressed as in the host's game`, and he stood dressed.
- **26.221, loot and barter: pass.** Take All on Pete's body at once after opening: no "taken by
  another player"; a buy and a sell at Chet's: the server made both trades, no "bought by
  another player". Neither client logged such a line in the whole run.
- **26.222, the pull back: no false one seen** in about 15 minutes of walking, admin trips and
  doors; the only pull back was the server's refusal of the door in combat, as meant.
- **Ten netbots for 60 s** beside the client: all joined, the server at 28 to 30 frames a second.

**Not checked**: two players at one container (the real "taken by another player" once); a
travel point and a bank terminal in combat; a lag spike's moves under 26.222's new numbers.

### 26.225 A death moves the player's things to its body even when one row is no item (2026-12-21, claude/project-thread-n8lby2)

**The owner's report** (2026-12-21): "у меня почему не проподают вещи после смерти" (his
things stay with him after he dies). **Cause** [observed, the owner's server log of
2026-12-21 21:42]: at each of Pavel's seven deaths the server logged `ops: Pavel's died
refused: 0x18000AE2 is no item` and `life: Pavel's things did not go to its body`. The
death's move (§26.45 operations) is one plan, checked whole: one row in the character whose
form is no item of the server's load order (0x18000AE2; the same armour was spawned that
evening as 0x17000AE2, so [hypothesis] a row kept under an earlier load order) refused the
move of all 65 stacks. The body (Duffle Bag) was made empty, went after 60 s as an empty
bag, and the player kept everything. The other player (sex), with no such row, lost his
things as meant.

**Fix** (`server/life.rs`, server only, no protocol or schema change):
- A row whose form the server does not know as an item (`Holdings::known`) stays with the
  player and is named once in a warning (`carries N row(s) that are no item of this load
  order`); everything else goes to the body in one move, as before.
- Should the one move still be refused (any other reason), each stack is moved alone, so
  only the stacks that cannot move stay with the player (`… went one by one; left with it:
  […]`). A death is never all or nothing again.
- The stray row itself is not deleted (the player's data; an admin can decide).

**Live check for the batch**: a character with a row of a form that is no item (or the
owner's Pavel): dies, the body holds everything but that row, the client's inventory is
empty but the kit; the server log has the new warning and no `did not go to its body`.

### 26.226 Goods bought come at once, not with the server's whole inventory seconds later (2026-12-21, claude/project-thread-8sxnu5-trade)

The owner, 2026-12-21 after batch 30: what he buys still comes into his inventory 5-7 s after
the trade. The netcup server's log of that evening [observed]: every barter ("Pavel traded
with Vendortron ... bought 2") is followed 7-10 s later by "holdings: Pavel's items part from
the server's twice in a row: the server's are sent", for both players and every trade. The
inventory checksum comes every 5 s and two that part are answered with the whole inventory,
so the client did not hold the goods for at least those 5 s.

Cause: the merchant's view that the trade changed (`Stashes::touched`) and the trade's answer
(`Trade::Done`) wait for the same write and come together; the client took the view first
(the day's client log: "bought by another player" 15 ms before "the server made the trade",
§26.221). The view put the merchant's goods as the server has them after the trade, so the
goods bought were no longer in the merchant's container when the answer settled the trade
(`nvf_play::menu::model::settle`): `World::transfer_at` moves what is there and moved none,
without an error. The player paid, the goods came only with the server's inventory
(`CharSync`), and what it sold stood twice in the merchant's list until the next view.

Fix (client only, no protocol change): while the player's own barter waits for its answer
(`OnlineTrade::barter_waiting`), the open merchant's `Seen`, `Units` and `View` messages are
held (`Stashes::barter_held`) and taken in the first frame after the answer settled the
trade (or its refusal). Clippy only; live check in its batch: buy and sell at Chet and at
Vendortron, the goods in the inventory at once, no "part from the server's" line after it in
the server's log.

### 26.227 The gate takes a table game's messages at the player's frame rate (2026-12-22, claude/project-thread-3iltx4)

Left open by batch 23 (26.184): at the slots and the roulette wheel the gate dropped an honest
player's messages (`gate: player 4: 28 message(s) dropped (table game: too often)`, 81 lines in
four minutes). **Cause** [observed in the code]: a table's view goes to the server at once when
it changes (`Session::set_table`), and the views of the slots and the roulette carry the seconds
the reels or the wheel have turned (`tables::publish`, `elapsed`), so while they turn there is
one message a frame: 60 a second and more, against the row's 30. The player's actions at the
table (a spin asked for with its bet) go by the same kind and so the same bucket: with the
bucket empty a bet could be dropped too.

**Fix** (server only, no protocol change): the row is `[300, 600]` (a second, at once), over a
240 Hz screen's one a frame, and the sample in tools/online/server/server.toml says the same.
What a message may do is unchanged: the server's own checks of the stakes and spins, and
the size limit (`TABLE_MAX`). A server.toml that sets `table-game` itself keeps its own numbers.

Not done: the view need not go each frame (the others could count the seconds themselves);
that is a client change for the replication work, not this one.

**Batch check**: a few minutes at the slots and the wheel, no `table game: too often` in the
server's log, the bets and wins right.

### 26.228 Batch 31: a death's things go whatever the rows, goods bought at once, the tables' messages (2026-12-22, online/batch-31)

`online/p1-server` 6ee237c2d with three branches merged: `claude/project-thread-n8lby2` (26.225,
PR 29), `claude/project-thread-8sxnu5-trade` (26.226, PR 28; its note was 26.225 on its branch)
and `claude/project-thread-3iltx4` (26.227, PR 30). **Protocol 211 and schema 16 unchanged.** The
build is the merge itself, 098054df2: no fault had to be fixed in the batch.

**Checked before the live check**: clippy of `nvf-net`, `nvf-play` and `nvforever` with
`-D warnings`. The gate's tests were **not run**: the release test binary was still building
after 25 minutes and was stopped, so `a_spinning_tables_views_and_bets_are_all_taken` has never
run here. No other test suite was run (the owner's standing word).

**Live check** (`--release`; the server on a copy of the owner's server.toml, with four more
plugins, its own port and a test admin; no `[gate]` row active; two windowed clients over the
agent bridge):

- **26.225, a death with a stray row: pass.** The row 0x18000AE2 was put in the test character's
  items (no plugin of that index in this load order). A deathclaw killed it: `carries 1 row(s)
  that are no item of this load order (0x18000AE2): they stay with it, the rest goes to its
  body`, then `its body is 0xFF04D004, 11 stacks in it`. The database and the bag's window have
  the same 11 stacks; the player has the start kit and the stray row; no refusal in the log.
- **A normal death: pass.** Nine stacks (2101 caps among them) in the body, the player has the
  start kit, no warning.
- **26.226, trade: pass.** Chet: a .357 barrel for 354 caps (462 -> 108, his 608 -> 962), 0.16 s
  from the ask to the trade made in the client. Vendortron: a barrel sold, a .357 Magnum
  Revolver bought for the difference of 7 caps (2108 -> 2101), in the inventory 0.27 s after
  Accept, his list with the barrel at once. Seven trades in all: `the merchant's view held for this
  player's barter taken (3 messages)` after those looked at, the server's database the same as the
  client's, no "bought by another player", no "part from the server's" for the trader.
- **26.227, the tables: pass.** 27 spins at the slots and 17 at the roulette in Gomorrah, the
  last minute at 82 to 86 and 60 frames a second (twice the old row's 30): no `too often` in the
  server's log. Chips against the server's own lines: 400 given + 1826 won = 2226; the
  roulette's player +155, and 155 in its stakes and pays.
- **Ten netbots for 60 s** beside both clients at the tables: 10 of 10 joined, the server at
  29 to 30 frames a second, 13 to 17 ms of work a frame.

**Not checked**: the fallback that moves a refused death's stacks one by one (nothing refused the
move); a trade the server refuses while the view is held; a merchant opened by its talk (the test
aid opened the barter); a client over 86 frames a second at a table.

**Seen, not changed**:

- **A stray row makes the server send the whole inventory every 10 s after a death.** The
  client's game empties its inventory when it dies and cannot take the stray form back, the
  server still counts it, so every second checksum parts: 107 lines `Tester1's items part from
  the server's twice in a row` from the death to its next join (the join gives the row back, and
  the lines stop). Nothing is lost by it. One cause of that line without a trade; whether the
  owner's server has another is not known. Leaving forms that are no item out of both sums, or
  taking the row off the character, would end it.
- `tp <player> x y z` with outdoor coordinates does nothing for a player indoors: `tp` to a cell
  there first.
- `NewVegasAdditions.esm` is in the owner's plugin list and not on this machine: left out with a
  warning, so every later plugin's forms are one index lower than on a server that has it. A list
  that differs like this between runs is how a row becomes a stray one [hypothesis].

### 26.229 Loot in the game's own containers comes back (2026-12-22, claude/project-thread-b7t4w5)

Owner's report (2026-12-22): "the loot in the vanilla containers does not respawn".

- **Cause** [observed: counted in the owner's FalloutNV.esm]: only a container whose base
  has the Respawns flag got a clock (§26.28), as in the original. Of 6,906 placed containers
  109 have it, most of them merchants'. Of the rest 1,186 are empty by design, 119 are
  merchants', quests', scripted or persistent, and **5,492 are ordinary loot** (crates,
  toolboxes, desks, first aid kits): emptied once, empty for good. The trail caches came
  back because the world loot (§26.161) sets the flag for its own. 1,499 of the 5,492 also
  stand in zones that never reset, which §26.197 still honoured.
- **Change**: `[respawn]` `containers = 'all'` (the default; `plugin` is the old rule).
  `Game::container_refills` says which: a placed container with the flag, or one whose base
  carries something, runs no script, is neither a merchant's nor persistent, and whose
  contents and leveled lists name no quest item. Its clock (`container-hours`, 72 game hours)
  starts at a player's first take or put; when it runs out the contents are rolled again,
  with players beside it or not, in a never-resetting zone too. A player's house (a kept
  cell) is left alone, and one that holds a quest item then waits.
- Without the flag only the contents are made again (`World::reset_inventory`): the lock has
  its own clock, and what scripts did to the reference stays.
- **Already emptied ones**: at the server's start each container the database keeps as
  changed, that comes back and has no clock, starts one. That also heals a clock lost with a
  server that fell before its next snapshot.
- A player with the container open is sent the new contents at the reset.
- **Known consequences**: what players put in such a container goes at the reset (empty ones,
  banks and houses keep things); one-off finds lying in ordinary containers (skill books,
  named weapons) can be taken again every `container-hours`.
- Server only, no protocol or schema change. An older server.toml needs no new key.
- **Checked**: clippy (`-D warnings`) of fnv-game, fnv-sim and nvforever. Not run live: for
  the batch, empty Goodsprings' crate 0x0010B8CF, `time +73`: `back to its contents` in the
  log and loot in it, also with its window open; a restart in between; a house's
  container keeps its things; `respawn` lists the clocks.

### 26.230 A vendor keeps its trade beside a server's quest; restocks outlive a restart (2026-12-22, claude/project-thread-dbz2gg)

**Reported** (a player, through the owner): Chet's goods are gone, and it is as if his
dialogue opens twice and the trade is with a Chet that is not the real one.

**Found** (code, and the owner's client log of 2026-12-21; no log of the report's own time):

- With OnlineDailySample.esp loaded, Chet has a line of a quest that is not a master's, so his
  whole talk runs on the server (`Game::talks_on_server`). The daily's greeting comes first and
  lists its own topics, so the player was offered the daily and Goodbye and no trade
  [observed: the log's two talks]. The text above ("its barter stays in the player's game")
  was not so.
- A trading line said on the server opened the menu on the server (`ShowBarterMenu`), never the
  player's [code].
- A server's view replaced a conversation the player's own game was running [code].
- A barter the server refuses at its opening (out of reach of the server's merchant) was only
  logged there; the client had emptied its list and waited for goods that never came [code].
- A restock was counted from the server's start and forgotten when it stopped, while the bought
  out stock is kept in the database: a server started again more often than every 120 minutes
  never restocked anyone [code].

Which of these the player met is not known [hypothesis: the first or the last].

**Now**:

- The client puts the vendor's own trading and service lines (`Game::guest_lines`, from the
  masters' greeting) into the server's list, before its Goodbye. Picking one leaves the server's
  conversation and says the line in the player's own game, where barter, repair, crafting and
  Caravan already work. A server's row whose line opens such a menu is said there too, so a
  merchant of a server's plugin trades as well. Client only, no protocol change
  (`crate::remote_talk`). [design] What such a line's script does beside the menu (a personal
  quest's stage) then happens in the player's game, not on the server.
- A script on the server opens no menu there (one log line instead).
- One conversation at a time: a view that comes over one running here is left, and the server
  told.
- A refused opening tells the player (`trade.no-goods`, en and ru) and is a warning in the log.
- Each merchant's next restock is in the database by the wall clock (meta `vendor-restocks`):
  after a restart it comes when it was due, at once when that passed. A database without the
  key restocks a whole time after this build's first start. The restock's log line counts the
  stacks after they are rolled (it said 0).

**Checked**: `fnv-game`'s `online_guest_dialogue` tests (15, two of them new); clippy of
`fnv-game`, `nvf-play` and `nvforever` (the older `manual_range_contains` lints in `pool.rs` and
`armwrestle_arm.rs` allowed). `vendors`' new unit test is written and not run.
Nothing was built or played.

**For the batch's live check**:

- With OnlineDailySample.esp: Chet lists the daily, "Show me what you have for sale" and
  Goodbye; the trade opens with his goods; talked to again, the daily can still be taken.
- Without it: Chet as before, one conversation, goods and prices.
- `restock` 120: start, stop after some minutes, start again: `vendors` shows the time going on,
  not 120 minutes anew.
- Barter opened out of the server's reach: the notice, not a silent empty list.

### 26.231 The notice board: courier, warehouse, meat, hide, rare item (2026-12-22, claude/project-thread-16e9wj)

The owner's ask (2026-12-22): one board; taking any quest holds the whole board for an hour;
one quest at a time; a courier, a warehouse to clear, meat, a hide, a rare item. For the
warehouse the owner chose a copy of a cell of the game in a plugin of ours.

**The rules** (`scripts/quests/board.luau`, `[config.notice]`):

- The hold is a kept timer of the character (26.204), the job a character's variable
  (26.202): both outlive a leave and a restart. Finished, lost or given up, the hour runs on.
- **Courier**: the board offers one order a difficulty (from level 1, 8 and 16), drawn by the
  character and the hour, so that opening it again draws nothing else. The pay grows with the
  way. The parcel is an ordinary item and falls with the rest at death; it is taken over, and
  paid, as its bearer comes within 250 units of the NPC. A dead or absent NPC gets no orders.
- **Warehouse**: the kind (ammunition, medicine, weapons, armour, crafting parts) is the
  player's choice, the difficulty opens at levels 1, 8, 16 and 25. The run is farm.luau's
  (26.205, 26.209): one party a place, enemies by packs, a time limit, `/farm leave`. Paid as
  the last enemy dies; everyone comes out where they stood. Party members taken along get the
  same hour's hold.
- **Meat, hide, rare item**: one row of each an hour, the same for every player at any level,
  each row once before any comes again; a taken job keeps what it asked.
- The ten jobs the board had (26.208) are off it; they live on as the test's own manifest
  (`engine/nvf-lua/src/jobs-board.toml`). The Danger Ranch keeps its button and its own rules.

**The engine** (Lua API, `scripts/README.md`): `nvf.world.where(ref)`, `nvf.world.way(a, b)`,
`p:distance(ref)`, `nvf.world.fill(containers, preset)`; a teleport's spot may name a
worldspace. The way is straight, or straight to the load door that starts the way when the
NPC is in another space (`DoorGraph::first_door`): coordinates of two worlds are never
subtracted. Answers come a second after a reference is first asked about.

**The plugin** (`tools/online/make_warehouse.py` writes `OnlineWarehouse.esp` from the
owner's FalloutNV.esm; it is game data and is not committed): each place is a copy of an
interior cell under new FormIDs, with its navmesh, without actors, triggers, traps, loose
items, locks, owners and encounter zones; its load doors lead nowhere (since 26.234 they are the way out).
What only did something there (workbenches, terminals, containers past the 14) stays as
scenery with the same model, and a load door with a script became a door without one (the
first build left a hole in the sign factory's wall and lamps in the air [observed]). Added: the
entry marker (where the original's load door leads), ten enemy markers spread over the floor
that can be walked to from it, names for up to 14 containers; and the courier's parcel.

**From the data** [observed: FalloutNV.esm, 2026-12-22]: hides are left by coyotes, dogs and
three kinds of gecko only; no armed enemy above level 17 attacks on sight, so the last
difficulty is more of the Enclave's (level 13 to 17); lakelurk meat is rare (about a tenth of
them), so one piece is asked. Pay, times, levels, amounts and loot grades are defaults
[design].

No protocol change, no schema change. The live `package.toml` and `loot.toml` of a server
that edited its own need the new sections by hand.

### 26.232 The player's items no longer part from the server's every 10-20 s (2026-12-22, claude/project-thread-p5sk9y)

The owner, 2026-12-22: "Inventory расходится с server каждые 10-20 s даже без торговли", and the
stray rows batch 31 saw (26.228). **What parted** [observed, the owner's client logs of
2026-12-21, `holdings: the server's items taken ... changed here [...]`: the form and the count
that each whole inventory changed]:

- **Spent cases** (90 of the item changes, by far the most: 0x140AA4, 0x140AA5, 0x140AA7,
  0x140ADE). The player's game rolls the case a shot leaves and adds it; the server was never
  told, so after any shooting two checksums parted and the server's inventory took the cases
  away again. Now the combat notes each case (`nvf_play::online::casings`), the client asks for
  it as a gain from the ammunition (`Progress::Gain`, after the rounds are told) and the server
  gives it on the stand-in: only the ammunition's own case (AMMO DAT2 Consumed Ammo), at most one
  a round spent. The chance is still the client's roll.
- **An inventory that changes nothing** (119 times): a row whose form is no item of the load
  order (0x18000AE2). The server counted it, the player's game cannot be given it. Neither side's
  checksum counts such rows now (`holdings::sum`). The row stays on the character: should its
  plugin come back, so does the item.
- **Caps of a quest's reward** (7 of 7 rewards): `take_online_reward` ran outside the played world
  (`script::with_world`), so the caps and the item went into an empty one: "180 caps added" on the
  screen, and the caps 5-10 s later with the whole inventory. Now in the world, as a script's
  change already was.
- **Things dropped** (six kinds of item came back into the inventory and went again 10 s later): a drop
  is off the player at once and goes to the server only when it lies still; a checksum between
  the two parted, and the whole inventory gave the things back. Now no checksum goes while a drop
  has not come to rest or the items moved in the last 2 s (`holdings::QUIET`, at most 60 s), and
  a whole inventory older than the player's last move is not taken (at most two in a row; the
  needs that come with it are).
- **Rounds never told** [in the code; single rounds of ammunition in the log fit it]: the server's
  count of one item (`CharDelta`) dropped every fall waiting to be told, so what was fired in the
  second before a reward or a refusal stayed on the server. Now only the items told are settled
  (`Tracker::rebase_some`).

The other parted inventories of those logs were the refused deaths and the goods bought, fixed
by 26.225 and 26.226. **No protocol or schema change**; the server and the clients should be
updated together (an old client still never tells its cases).

Checked: clippy of `nvforever` and `nvf-play` with `-D warnings`. New unit tests in
`server/holdings.rs` (a count told keeps the other falls; cases asked after their rounds; a
stray row and an outdated inventory), not run (the owner's standing word).

**Live check for the batch**: two or three magazines of 9 mm or 5.56 mm fired, wait 20 s: the cases
stay, no "part from the server's twice in a row" in the server's log. A job board reward: the caps
at once. Several things dropped quickly from the Pip-Boy down a slope: none comes back. A character
with a stray row dies: no such line every 10 s after it.

### 26.233 Batch 32: loot comes back, a vendor beside a quest, the notice board, the items' sums (2026-12-22, online/batch-32)

`online/p1-server` 8a9e5dce9 with the branches of PRs 31 to 34 merged (26.229 to 26.232), and one
fix found by the live check. **Protocol 211 and schema 16 unchanged.** The build is 198a12ae6.

**Fixed in the batch**: at a server's start `world_respawn` ran a second before the houses' first
round had said which cells are kept as they are, so due containers of an owned house got their
first contents back [observed: 0x001770AC and 0x001770AD in GSAbandonedShack, "waits: its cell is
kept as it is" before the restart, reset one second before the houses were read after it]. Nothing
is reset by its clock now until that round was made (`housing::cells_known`).

**Checked before the live check**: clippy of `fnv-game`, `nvf-lua`, `nvf-play` and `nvforever` with
`-D warnings` (`manual_range_contains` allowed), after the fix of `nvforever` again; `fnv-game`'s
`respawn` (6) and `online_guest_dialogue` (15) tests and `nvf-lua`'s (26). No other suite was run
(the owner's standing word).

**Live check** (`--release`; all but the house and the bots on 984477562, the merge before the
fix; the server on a copy of the owner's server.toml with his quests and
loot files of this batch, its own port and database; two windowed clients over the agent bridge):

- **26.229, containers: pass.** The Goodsprings crate 0x0010B8CF emptied, `time +73`: "back to its
  contents" and loot in it; again with its window open (the contents came into the open window);
  again with a server restart between the emptying and the reset. Eight containers emptied by
  earlier builds got their clocks at the start. `respawn` lists the clocks. After the
  fix, on the build itself: three due containers of an owned house still "waits: its cell is kept
  as it is" after a restart, and 50 rounds put in one were there.
- **26.230, vendors: pass.** With OnlineDailySample.esp Chet lists the daily, his trade line and
  Goodbye; a purchase was made (1 cap); in the next talk the daily was there and was taken
  (OnlineDaily stage 10). Picking the trade leaves the server's talk, so the daily is not in the
  list until he is spoken to again. One conversation at a time in both logs. Without the plugin
  Chet has his trade and Goodbye, 38 stacks. The restock's clock went on over a restart (117.0,
  then 115.3 min); `restock all` restocked and started it anew.
- **26.231, the board: pass.** Courier (115 caps, 125 XP), also with a death on the way: the parcel
  lay in the bag, no pay without it. Warehouse 1 alone (Easy, 150 caps) and 2 with a party of two
  (Medium, 350 caps each): both rewards at the last kill, `/farm leave` brings back. Meat,
  hide and rare item paid. One job at a time, the hour's hold, a tier's level, a restart with a job
  taken: as written. No budget strike of the script. The tiers' levels were lowered for the test;
  Hard was not played, Deadly (12 Enclave) was entered and left.
- **26.232, the items' sums: pass.** 125 rounds of 5.56 mm and 26 of 9 mm fired, 20 s waited: 39
  and 5 cases stayed, no "part from the server's". A board reward's caps within 2 s. Eight things
  dropped one after another on a slope: none came back in 30 s. A character with a stray row died
  seven times: no such line after it.
- **Ten netbots for 62 s** beside both clients: 10 of 10 joined, the server at 30 frames a second,
  10.9 ms of work a frame (most 13.3; 11.0 without them).

**Not checked**: the notice of a refused barter (`trade.no-goods`); a turn-in with nothing in hand;
`containers = 'plugin'`; Danger Ranch (below).

**Seen, not changed**:

- **Danger Ranch moves nobody**: the owner's MPFarm.esp of today (1,223,022 bytes) has no
  `MPFarm02Enter`, `MPFarm02Exit` or `MPFarm02Loot01` to `03` (an older one, 1,422,762 bytes, had
  them). The job is taken and the player told to clear the farm, and stays where it is
  (`no reference "MPFarm02Enter"` in the log).
- **Godmode still parts the items.** A god's game spends no rounds, the server takes the round of
  each hit it judges (§26.21) and keeps it as an advance (`Kept::advanced`). So "part from the
  server's twice in a row" comes while a god fires, and after godmode the advance swallows as many
  real rounds, until the player leaves. Not charging a god's hits would end it.
- **Merchants' chests get a container clock at a server's start** (54 seen by name after `restock all` and a
  restart): the clocks are started before `vendors` takes the Respawns flag off those chests.
  They only stand in `respawn`'s list: run out (`time +73`), none was reset and they were gone.
- Leaving a warehouse with enemies alive closes the job as lost for the whole party with the words
  for "everyone fell".
- A warehouse tier asks the level the game shows: level-ups not yet spent do not count.

### 26.234 Out of a warehouse by its door, and nothing left lying in it (2026-12-22, claude/project-thread-16e9wj)

The owner, after batch 32: how does one get out (the way was `/farm leave` alone); it should be
the door; and such places must be cleared wholly, what lies on the floor too.

- **The door**: `make_warehouse.py` makes each load door of the copied cell a terminal with that
  door's model (`<cell>Exit01`..., prompt "Leave"), so E on it reaches the server the way the
  board's own terminal does and a player's game needs nothing new. farm.luau's `doors` lists
  them: cleared, the player is out at once; not cleared, a window asks first, since leaving
  loses the job for that player. Somebody inside who is no taker is let out too. `/farm leave`
  stays. An `OnlineWarehouse.esp` made before this has no such doors: it must be made again.
- **The cell's reset** (`nvf.world.reset_cell`, `respawn::sweep_cell`) also takes away what was
  made at run time and lies there: loose items whoever dropped them (the enemies' weapons, the
  players' things, laid mines), bodies, and dead players' bags with what is in them; their rows
  in the database too. Players' stand-ins stay. It runs as a run ends and again as the next one
  is taken, before its enemies come, so that a restart or an admin's visit leaves nothing. The
  Danger Ranch's reset does the same.
- So what a player who died inside had on it is gone when the run ends, unless a party member
  took it out: nobody could come back for it before either, the place being closed.

No protocol change, no schema change. **Checked**: nvf-lua's tests, clippy of `nvf-lua` and
`nvforever`. Batch check: E on the door before and after clearing; a dropped item, an enemy's
weapon and a bag inside are gone for the next taker.

### 26.235 Item tiers and goods for every merchant (2026-12-22, claude/project-thread-d7um7x)

Owner, 2026-12-22: presets by tier for weapons, armour, ammunition and medicine, to be used for
merchants and for loot; and goods for every merchant, meant for multiplayer. Data files only
(`economy/loot.toml`, `economy/vendors.toml`): no code, protocol or schema change.

- **Five tiers** `[design]`, by what the data itself grades `[observed: FalloutNV.esm's WEAP, ARMO,
  AMMO and ALCH records, read with this repository's loaders, 2026-12-22]`: a weapon's required
  skill (0, 25, 50, 75, 100), body armour's DT (to 6, 6-12, 15-16, 17-20, 20 and power armour); a
  tier's ammunition fires each of its weapons (Rechargers make their own); medicine by strength.
- **Loot**: `weapons-t1..5`, `armor-t1..5`, `ammo-t1..5`, `meds-t1..5` (a roll for one container) and
  `cache-t1..5` (some of everything, as a container takes one preset only). None names a container:
  add `containers = ['<Editor ID beginning>']` (§26.161), or name the preset in `events.toml`.
- **Merchants**: `shop-guns`, `-energy`, `-explosives`, `-melee`, `-ammo`, `-cells`, `-armor`, `-meds`,
  each `-t1..5`, and `shop-chems`, `-food`, `-bar`, `-repair`, `-holdout`. 42 rules cover the merchants
  that sell goods, by NPC base, beside the game's own goods (`keep`): tier 1 in Goodsprings and
  Primm, 2 along the road, 3 in the camps and Freeside, 4 and 5 at the Gun Runners, the Van Graffs,
  the Brotherhood and Hoover Dam. Restocks take 45 to 180 minutes, longer for the higher tiers.
  Merchants with one container share one rule: two would undo each other's restock.
- **Left alone**: those with only caps for Caravan, the gift shop, the water pump, Malcolm Holmes and
  Dead Money's vendors stay under `[default]`. `[scripted]` (`restock = 0`) takes the Lucky 38's
  upgrades and the Sink's terminal off the server's clock: a restock makes the container as its
  plugin has it, and the Sink's is empty there `[observed]`, so a script must fill it `[hypothesis]`.
- **Left out of the tiers**: named weapons and armour, quest items, faction armour, add-on items
  (only `shop-goodies-dlc2` and `-dlc4`, for those add-ons' own merchants).
- **Checked**: both files read by the server's own parsers (96 presets, 44 rules); every item exists
  and is playable, every merchant is one, no shared container has two rules; the mean value of a
  roll goes up by tier (`cache`: 147, 468, 1113, 2309, 2947 caps). **Not checked**: in the game.
- **Live check for the batch**: `vendors` lists 44 rules with merchants in each; Chet, the Vendortron
  and Gloria Van Graff show their tier's goods; no `is no form of this load order` in the log.

### 26.236 Batch 33: out of a warehouse by its door, goods by tier (2026-12-22, online/batch-33)

`online/p1-server` a81d26d88 with the branches of PRs 35 and 36 merged (26.234, 26.235), and
three fixes. **Protocol 211 and schema 16 unchanged.** The build is 5cb53bff3.

**Fixed in the batch**, each its own commit:

- **0ae938363**: the head of `vendors.toml` says again what each key does and names the window's
  commands (26.235 had cut it). Comments only.
- **eaf515cd8**: a dead player's bag, swept with the warehouse as the server restarted, stayed for
  good in the game of a client that lived through the restart [observed]. A guest's shadow is
  empty after a restart, so a created thing gone meanwhile looked like one it never saw and was not
  told of. What the guest's own digest names is sent now (`replication.rs`, `gone_unseen`).
- **5cb53bff3**: a plugin made anew moves its FormIDs, and the kept world put the old references'
  states on the new ones. With the first OnlineWarehouse.esp's world, warehouse 2's enemies came in
  a cell that is none now, and the job could not be done [observed]. At the restore a placed
  reference whose kept base is not its placed one, or whose kept cell is no cell of the load order, is
  as placed again (`World::drop_moved_states`), with a line `snapshot: N placed references are not
  the ones it kept`. On that world: 28, all of OnlineWarehouse.esp. Not caught: a state whose old and
  new reference have the same base and a cell that still exists. A script's SetBaseForm on a placed
  reference is undone by a restart too.

**Checked before the live check**: clippy of `nvf-lua`, `nvforever` and `fnv-sim` with `-D warnings`
(`manual_range_contains` allowed); `nvf-lua`'s tests (26) and `fnv-sim`'s `placed_hot` (4, one new).
No other suite was run (the owner's standing word).

**Live check** (`--release`; the server on a copy of the owner's server.toml with this batch's files,
its own port and database, the tiers' levels lowered; two windowed clients over the agent bridge).
The first part ran on the build before the two code fixes, marked (1):

- **26.234, doors: pass.** Before clearing (1): the window; Stay changes nothing, Leave takes the
  player back to the board, the job lost, no pay. After clearing: out at once, paid once, by each of
  MPWare01Exit01, 02 (1), 03 and MPWare02Exit01.
- **26.234, nothing left lying: pass.** A drop, the enemies' weapons, bodies and a dead player's bag were
  gone for the next taker on the client; a Stimpak outside stayed. Over a server restart the bag
  failed on (1) and passes on the build.
- **26.234, leaving: pass** (1). `/farm leave` as before. Of a party of two one left by the door
  before clearing: it was out, the other's job went on and was paid.
- **An old world: pass.** The world of batch 32, kept with the old plugin: warehouse 2's five
  enemies stood in it, it was cleared and left by its door.
- **26.235, rules: pass.** `vendors`: 44 rules, 86 merchants, none empty, nothing "is no form of this
  load order". `restock all`: 86 restocked, every merchant's caps within its rule.
- **26.235, goods: pass.** Chet, the Vendortron, Gloria Van Graff, Doc Mitchell and James Garret show
  their tier's goods beside their own; one thing bought and one sold at each.
- **Ten netbots for 62 s** beside both clients: 12 on the server, 30 frames a second, 12.4 ms of
  work a frame (most 14.7).
- **The owner's folder**: a copy of the test build's server folder starts with the new files; so
  does it with the netcup pack installed on it and the new plugin.

**Not checked**: a trade with a merchant under `[default]` or `[scripted]`: they restock, but Sarah
Weintraub offered no trade line to the test, and the Lucky 38's and the Sink's terminals were not
visited. Doctor Usanagi offered no trade line, Samuel slept and Roller was hostile. Tiers above Easy.

**Seen, not changed**:

- **A bought ammunition box is lost.** Its script (OnAdd, then GameMode) gives the player the
  rounds and removes the box; the server takes the removal and not the rounds, so the player has paid
  for nothing (68 caps for "Ammo Box, Electron Charge Pack, Bulk") [observed]. Older than this batch: an
  item a client's script gives is taken back (25, "Harvests asked of the server"). The game's own
  goods of many merchants hold such boxes.
- **Goods a merchant cannot sell do not show** (its AI data's services): the armour of `[van-graffs]`
  [observed]; from the data also cells and armour of `[gibson]`, `shop-repair` of `[188-store]`,
  Samuel's Stimpaks, Michelle's drinks and the chems of `[motor-runner]`. The travelling merchants take
  theirs from their class and were not worked out.
- `restock all` takes in `[scripted]` too: the Sink's terminal was made empty, as its plugin has it.
- An actor asleep in bed is where its bed is for the clients and elsewhere for the server: Chet at
  04:30 could not be spoken to ("781 units away, more than 600").
- Loose things made before a run are sent to each guest again every 9 s or so ("its own change");
  as much in batch 32's logs.
- A lone player who dies in a warehouse loses its bag, caps too: the place is swept (26.234).
- The other party member is told nothing when one leaves by the door; the log calls it `failed_dead`.
- The agent bridge names the warehouses' enemies by Editor ID (`LvlRaider1GunVar`); the screen was not
  looked at.
- `MPFarm.esp` still has no `MPFarm02Enter`, `MPFarm02Exit` or `MPFarm02Loot` (26.233).
