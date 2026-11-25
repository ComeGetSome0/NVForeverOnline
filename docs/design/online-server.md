# Online mode on a dedicated server (design proposal)

Status: **proposal for the owner's decision** (2026-11-25). Nothing here is built yet.
Private co-op fork only, like `coop-replication.md` and `coop-save.md`. Section 13 lists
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
- A server browser, accounts or matchmaking. A player joins by address and a server
  password (§9.4). Anything bigger is a later design.
- Native server plugins (DLLs). Server logic beyond scripts goes through code mods.
- Changing solo play. With no server running, no new code path runs, and saves stay
  byte-identical, as `coop-replication.md` R1 requires of co-op.

## 2. Where we start

What the co-op fork already has, and what each part gives the server [observed]:

| Part | Where | What it gives |
|---|---|---|
| The host runs the world, guests draw it | `engine/nvf-coop/src/net.rs` module notes | The server is a host. Players are guests. |
| Change log, reliable stream, compact actor stream (replication phases 1-3) | `engine/nvforever/src/coop/replication.rs`, `engine/nvf-coop/src/{repl,rel}.rs` | A guest's world changes only because the host said so. Actors are sent at 20, 10 or 3 Hz by distance, 18 bytes each. |
| A guest runs no world logic | `Game::world_logic_off`, `crates/fnv-game/src/game.rs:1897` | Clients already run no quest, object or AI scripts. |
| Areas around guests away from the host | `engine/nvforever/src/coop/areas.rs` | The host loads 5 x 5 cells around each guest for scripts, packages and AI. |
| Fights away from the host | `engine/nvforever/src/coop/far_combat.rs` | Settled by numbers: the host has collision only around its own player. |
| Each other player is an actor in the host's world | `stand_ins`, `engine/nvforever/src/coop.rs:2506` | A player's place in the world, its hits, its death. |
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
  (`decode_hit`, `engine/nvforever/src/coop.rs:2137`).

## 3. The model: the server is a host with no player

[design] The server is the co-op host with three changes:

1. **No window and no rendering.** The same `nvforever` program, started with
   `--server`: Bevy without a window or a renderer, keeping the systems that simulate the
   world (the script runtime, AI, combat, physics, `fnv_sim::World`). The co-op tests
   already build apps this way (`MinimalPlugins`, `WindowPlugin { primary_window: None }`,
   `engine/nvforever/src/crash.rs:1032`) [observed]. A separate lean server binary
   without Bevy is possible later, once it is clear which systems the server needs.
2. **Its own player is parked.** `PLAYER_REF` still exists, because much of the game
   assumes it [hypothesis: streaming, detection and scripts read it everywhere; to be
   listed in phase 1]. On the server it is disabled, invulnerable, ignored by AI and
   detection, and left in an empty cell. No cell is loaded around it.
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
  [hypothesis: the list is not known]. Phase 2 builds the list from the data
  (`fnvtool online quests`: each Start Game Enabled quest of the masters, what its
  scripts call, which other records name it), and the owner rules on each one. The
  list lives in a file the server reads, so a server's content can change it.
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

[hypothesis] The script runtime reads `player` in one place (the reference it resolves
for the player). If so, the subject is a value set around each script run and read
there. Phase 5 checks it.

### 5.2 What the world's actors take a player for

Already settled for co-op: every player is "the player" for friendship and enmity
(`Game::as_player`, `crates/fnv-game/src/coop.rs:875`) [observed]. On the server that
stays: the players are one side. PvP and factions among players are a later design
(§13, D6).

### 5.3 Characters

A player's character lives on the server, not in the player's own save. [design] The
server keeps one file per character, the way `CoopPlayer` holds players 2-4 today
(actor, actor values, character, effects), plus the personal quests (§6). It is written
when the player leaves and every few minutes. The player's game keeps no save of its
own while on the server. The four-player limit of the co-op save does not apply: these
files are separate.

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

[hypothesis] Quest state is held in one place in `fnv_game::Game` (stages, objectives,
script variables of the quest's script). If so, a per-player copy can sit beside it and
be chosen by the subject. Phase 5 checks it.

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
| `GetRealTimeSeconds` | Seconds since a fixed date, from the server's clock. Survives restarts. |
| `IsOnlineServer` | 1 on the server, 0 in solo and co-op. Lets one plugin serve both. |
| `GetPlayerCount` | Players on the server now. |
| `GetNthPlayer n` | The actor of player `n` (0-based, in join order), or none. |
| `IsPlayer ref` | 1 when `ref` is a player's actor. |
| `GetSubjectPlayer` | The current script's subject (§5.1), or none. |
| `GetQuestParticipantCount quest` | Players who took part in a shared quest (§7). |
| `RewardParticipants quest xp caps [item count]` | Pays each participant. |
| `ClearQuestParticipants quest` | Starts a new round of an event. |
| `ShowMessageToPlayer ref message` | A message on one player's screen. |

Each is listed in `schemas/` with the other functions, so the GECK-style compiler and
`fnvtool script` know it. A plugin that calls them still loads in the original game, where
the call fails to compile [hypothesis]; such plugins are for NVForever only.

## 9. Networking for many players

### 9.1 Limits

[design] `MAX_GUESTS` stops being a protocol constant. The server sets its own cap
(`max_players`, default 16); the Hello answer carries it. Slots and ids become a `u16`
where they are a `u8` today. The protocol version goes up once for all of §9.

### 9.2 What each player is sent

The compact actor stream already rates actors by distance and view [observed:
`replication.rs` module notes]. [design] Each player is sent only what is within its own
area (§3, `areas`): actors, changes, presence, speech lines, sounds. The other players are
sent like any actor. Budget per player: `coop-replication.md` R4's 30 KB/s in a busy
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

[design] No Steam, no lobby code. A client connects to an address and port, with the
server's password if it has one. The server keeps a token per character, so a player
coming back gets their character. UPnP and Steam relays (`reach`, `steam`) are not used.

## 10. Simulation at scale

[hypothesis] The cost that grows with players is the areas: 5 x 5 cells each, with
scripts, AI and packages. Twenty players apart is about 500 cells, a large share of the
Mojave. [design]

- **Physics in every area.** Collision around each player, not only around the parked
  host, so fights everywhere use the real combat code and `far_combat` is no longer
  needed on the server. The physics world gets one region per area, and overlapping areas
  share one.
- **Measure first.** Bots: the quest pilot (`nvforever --play --pilot`) plays the game
  headless as a player [observed: `docs/status.md`, Quest pilot]. A pilot run as a client
  is a bot. Load tests with 5, 10, 20 bots, recorded with `tools/stress` and
  `tools/profile`.
- **Threads only after measuring.** `Game::tick` is one thread. If the measurements show
  it is the limit, areas that share no cell can be ticked apart. That is a big change and
  not part of the first phases.

## 11. Time, pause and saves

[design]

- **No pause.** A player's menus, Pip-Boy and dialogue pause nothing on the server.
  VATS is the real-time kind only (`rt_vats`).
- **No waiting, sleeping or time skips.** Wait and sleep are refused with a message.
  Fast travel moves the player without moving the clock.
- **The clock runs.** Game time runs at the timescale. The owner chooses whether it
  follows real time (§13, D4).
- **Saves.** The world on the server, every few minutes and on shutdown; characters
  separately (§5.3). Players cannot save or load.

## 12. Phases

Each phase is shippable alone and has its own issue and branch.

| Phase | What | Done when |
|---|---|---|
| P1 | `nvforever --server`: no window, parked player, everyone a guest, same 6-player cap | Two clients play together on a server with nobody at it, as they do in co-op today |
| P2 | Content mode `quests = own`, system-quest list from the data | A server with only the masters runs no story quest; the list is reviewed |
| P3 | §8's functions for shared events: real clock, `IsOnlineServer`, players, participants, rewards | A sample plugin's event repeats every N minutes and pays everyone who took part |
| P4 | Player cap from the server, `u16` ids, per-area interest | 16 bots on one server; bandwidth and frame time recorded |
| P5 | Subjects (§5.1) and personal quests (§6.2) | A sample daily that each of two players takes and finishes on their own |
| P6 | Authority (§9.3) | Forged hits and speeds are refused; PvP applies both sides' perks and Damage Threshold |
| P7 | Physics in every area (§10) | `far_combat` unused on the server; a fight far from everyone plays as one near |
| P8 | Code mods' server hooks | After `code-mods.md` M1-M3 |

P1 and P2 do not depend on each other. P3 needs P1. P5 needs P1 and P3.

## 13. Decisions for the owner

- **D1. Cap of the first server.** 16 players proposed. Higher needs P7 and measurements.
- **D2. System quests.** Phase 2 lists the masters' quests that drive systems. Which of
  them stay on?
- **D3. The masters' world.** Keep placed NPCs and vendors as they are (proposed), or
  start from an empty Mojave the server's own plugins fill?
- **D4. Game time.** At the timescale (as now), or one game hour per real hour?
- **D5. Death.** Respawn at a fixed place with the inventory (proposed), or drop it?
- **D6. PvP.** Off (proposed), on everywhere, or by zone?
- **D7. Characters.** New characters only on the server (proposed), or import from a
  solo save?

## 14. Risks

- **`PLAYER_REF` everywhere.** If the parked player is not enough (§3), the number of
  places to change is large. Phase 1 finds out first, before anything else is built.
- **Script subjects.** If `player` is resolved in many places rather than one, §5.1 is a
  big change in the script runtime. Phase 5 starts with that check.
- **Areas cost.** If 20 players need more than one thread can give, the server needs
  threads (§10), and that is the biggest change in this design.
- **Two modes to keep.** Co-op with the original quests and the online server share most
  code. Every change for the server is checked against co-op with the smoke scenarios.
