# Server scripts (Lua)

An NVForever online server runs its owner's scripts in [Luau](https://luau.org), on the
server only (online-server.md §26.63). No player's game gets or runs a script, and the
protocol carries none: a script acts only through the server's own operations (an item
given goes through the same path, journal and database as the console's `give`), and the
players see what it did the way they see anything else the server does.

## Turning them on

In `server.toml`:

```toml
scripts = 'scripts'      # this folder, beside server.toml
lua-budget-ms = 2        # all packages' time a frame
lua-call-ms = 50          # one call, before it is cut
lua-hook-ms = 5        # one hook (chat filter, damage...)
lua-memory-mb = 64       # each package's memory
```

Each folder in it is a **package**: its `main.luau` and its `package.toml`. A folder whose
name starts with `.` or `_` is left out.

```toml
enabled = true
permissions = ["items", "chat"]   # what it may do (below)
[config]                          # anything: nvf.config in the script
caps = 100
```

## The console

| Command | What it does |
|---|---|
| `lua` | every package: on or off, time, memory, calls, errors, cuts, commands |
| `lua reload <package>` | read it again without a restart; if the new one fails, the old one runs on |
| `lua reload all` | every package again |
| `lua off <package>` | turn it off until it is reloaded |
| `lua run <package> <code>` | run a line in the package (its answer printed) |
| `<command> ...` | a script's command typed at the console (its player is `nil`) |

`help` lists the scripts' commands too. The status line (`NVF-STATUS`) has `lua_ms`: the
most and the average milliseconds a frame in the last second.

## Limits

A script cannot read or write files, load code, or reach the network (`io`, `os`,
`loadstring`, `getfenv` are not there; `require` loads only the package's own files). One
call running past `lua-call-ms` is cut; a package that fails or is cut three times in a
minute is turned off and the admins are told (console and chat). Events wait for the next
frame when the frame's budget is spent. A handle on a player who left answers `nil` and
warns.

## Permissions

| Permission | Lets it |
|---|---|
| (none) | listen, read players and the world, tell or notify one player, show windows, keep its store, make commands, set timers |
| `chat` | `nvf.chat.broadcast`, `nvf.chat.notify_all`, `nvf.factions.tell` |
| `players.write` | `kick`, `teleport`, `heal`, `kill`, `set_av`, `perk` |
| `items` | `give`, `take`, `exchange`, `equip`, `reward`, `nvf.gift` |
| `bank` | `nvf.bank`, `nvf.factions.treasury`, and `bank =`, `treasury =` in an exchange |
| `world.write` | `nvf.world.spawn`, `despawn`, `reset_cell`, `fill`, `lock`, `unlock`, `respawn`, `nvf.events.open`, `close` |
| `world.console` | `nvf.world.run`: any console line on the server's game |
| `quests` | `nvf.quests.rule`, `start`, `stage`, `participant` |
| `hooks` | `nvf.hook` |

## The API (types: `nvf.d.luau`)

**Events** `nvf.on(name, fn)`: `load`, `unload`, `server_start`, `server_stop`,
`server_restart`, `player_join(p)`, `player_ready(p)` (in the world), `player_leave(p, why)`,
`chat(p, text, channel)`, `kill(killer?, victim)` (victim: `reference`, `base`, `edid`,
`name`, and `tag` when the package spawned it under one), `death(p, killer?)`, `respawn(p)`, `cell_enter(p, cell, from)`, `level_up(p, level)`,
`xp(p, amount)`, `item_op(p, kind, lines)`, `event_open(name)`, `event_close(name)`,
`object_respawn(reference)`, `quest_start(p?, quest)`, `quest_refused(p?, quest, why)`, `party_join(p, party)`, `party_leave(p, party)`,
`action_done(id, ok, why)` (every action returns an id), `ui(p, window, button, selected,
input)`, `activate(p, reference)` (a player used one of the package's terminals, below),
`use(p, what)` (a player used a thing the package named, or a spawn of its own, below),
`capture_start(p, point, faction)`, `capture_broken(point, faction)`, `capture_done(point,
faction, from?)` (the point by its short name in the captures' file, `from` who held it),
`house_bought(p, house, how)` (`buy`, or `give` by the operator), `house_sold(p, house, how)`,
`house_lost(p, house, how)` (`unpaid`, `evict`; its owner is perhaps away),
`casino_bet(p, bet)`, `casino_win(p, bet)` (`bet`: `game`, `against` = `casino`, `house`, `npc`
or `players`, `item`, `stake`, `won`, `place`; a win is what comes back for the stake, a stake
lost is not told), `travel(p, from, to)` (the travel points' names), `zone_enter(p, zone)`,
`zone_leave(p, zone)` (below), `faction_change(p, faction?, from?)`. `death`'s killer is a
player, the one who hurt the victim last; nil when no player did.

**Hooks** `nvf.hook(name, fn)` (permission `hooks`), each package asked in turn:
`chat_filter(p, text, channel)` → text, `false` (drop) or `nil` (keep);
`can_login(account, address)`, `can_damage(attacker, victim)`, `can_take(p, container, item)`
→ `true`, or `false, "why"`; `damage(attacker, victim, amount)`, `xp_reward(p, amount, why)`,
`barter_price(p, merchant, price, buying)` → a number or `nil`; `can_capture(p, point,
faction)` (asked when all else allows the start), `can_travel(p, from, to)` → `true`, or
`false, "why"` (the player reads why); `travel_price(p, from, to, price)` → caps for the trip,
taken as it starts. `can_damage` and `damage`
are asked of a player's hit on a player, so only with the server's `pvp = 'on'`. `damage`
gets the damage after the victim's armour (DT, DR, its perks), and the number it gives is
what the victim takes (its limb damage scaled with it).

**Commands** `nvf.command(name, {admin = bool, help = text}, fn(p, args, line))`: `/name`
in the chat (an admin's only for admins) or `name` at the console (`p` nil).

**Timers** `nvf.after(seconds, fn)`, `nvf.every(seconds, fn)` (0.05 s at least),
`nvf.at(game_hour, fn)`, `nvf.cancel(id)`.

**Players** `nvf.players.all()`, `count()`, `max()`, `get(name)`, `by_character(id)`. A
player `p`: `name`, `character_id`, `account`, `is_admin`, `ready`, `level`, `xp`, `hp`,
`hp_max`, `dead`, `cell`, `cell_name`, `interior`, `pos`, `valid`, `party` (its party's
number, nil in none), `party_leader`, `faction` (its players' faction's name, nil in none),
`faction_rank` (`Leader`, `Officer`, `Member`), `id` (its character's number: what its account,
its faction and a gift go by, and the same when it is away); `p:party_members()` (players), `p:inventory()`,
`p:count(item)`, `p:tell(text)` (chat), `p:notify(text)` (screen), `p:window{...}`,
`p:close_window(id)`, `p:give(item, count, why)`, `p:take(...)`, `p:equip(item)` (its
game puts it on once it holds it; permission `items`), `p:teleport(place)` (a
player, a reference's Editor ID, or a spot `{cell = "MPArena", x =, y =, z =, yaw =}`, yaw
in degrees), `p:reward(xp, caps)` (XP and caps as an event's reward gives them; permission `items`),
`p:heal(amount?)`, `p:kill()`, `p:set_av(name, value)`, `p:kick(why)`, `p:perk(id)` (one rank
more of a perk by its Editor ID, kept with the character; refused to who has every rank),
`p:respawn_rule{at = place or {places}, wait = 3, keep = true}` (its next deaths: back at
one of the places in turn after `wait` seconds, no kit; `keep`: no body, it keeps what it
carries; `p:respawn_rule(nil)` gives it the server's own way again).

**Exchanges** `p:exchange({take = {{"SpareParts", 3}}, give = {{"Stimpak", 1}}, caps = 20, xp =
50, perks = {...}, bank = -100, vars = {name = value}, clear = {"name"}, timers = {name =
seconds}, store = {key = value}, forget = {"key"}, why = "a job"}, function(ok, why) ... end)`:
all of it at once or nothing (permission `items`). It is refused when the player has too little
or has left, an item is none, or something it writes (the player's variables and timers, the
store's rows) is no longer as it was at the ask: two hand-ins of one job in one frame pay
once. The items, the accounts and the rows are one write of the database; the XP and the perks
come after it. **Write a job as an exchange, never as `take` then `reward`**: a refused `take`
does not stop the `reward`. `bank` is caps onto the player's account, below 0 off it.
`nvf.exchange({ {player = p, ...}, {account = id, bank = 50}, {faction = "Khans", treasury =
-50}, {store = {...}} }, why, fn)` does it for several: 32 parts at most.

**Players who are away** `nvf.characters.get(name or number)`: `id`, `name`, `faction`, and
`player` when it is here; nil for a name nobody has or two begin with. `nvf.gift(p or number,
{give =, caps =, xp =, perks =, note = "words for its screen", why =})` is kept until the
character plays, over a restart too, and comes once (64 at most wait for one character, a package).

**The bank** (permission `bank`) `nvf.bank.balance(p or number)`, `add(p or number, caps, why,
fn)` (below 0: off it), `transfer(from, to, caps, why, fn)`: no fee, here or away; refused below
0, over the bank's own limit, and off a frozen account. Each is a line of the account's journal.

**Factions** `nvf.factions.list()`, `get(name)`, `of(p or number)`: `name`, `founded`, `treasury`,
`strength`, `points` (short names), `captures`, `rivals_killed`, `loners_killed`, `members`
(`id`, `name`, `rank`, `player` when here), the leader first; `tell(name, text)` on the screens
of its members, `treasury(name, caps, why, fn)`. `nvf.captures.list()`: `id`, `name`, `owner`,
`capturing`.

**Zones** `nvf.zones.add("gate", "MyTrigger")`: an area of the package's own; it hears
`zone_enter` and `zone_leave` for it, and nobody else does. Where: `"cell:MyCell"`, a placed
reference (a trigger box: its volume; else a sphere, `"MyMarker 800"`), `"point:gate 800"` (a
point of the quest editor's) or `{cell =, x =, y =, z =, radius =}`. `nvf.zones.players("gate")`,
`p:in_zone("gate")`, `remove("gate")`; 64 a package. Who is where is looked at twice a second;
one who leaves the server is `player_leave` alone.

**The Pip-Boy's quests** `p:journal{ {id=, name=, text=, state = "running" | "completed" |
"failed", objectives = { {text=, done=}, "words", ... }}, ... }`: the player's whole list of
the server's quests, shown in its Pip-Boy beside the game's own (48 quests, 8 objectives
each at most; an empty table takes them away). The same `id` keeps its place in the list.
They are no quest records: no script of the game runs for them, and no HUD notice knows
them. An objective still to do may name its place, `at`: a reference's Editor ID, a spot
`{cell =, x =, y =, z =}`, `{npc = "GSEasyPete"}` for an NPC where the plugins put it, or a
spot with `tag =` for the package's own spawn that stands there. The active quest's are
marked on the maps and the compass (indoors at the doors on the way), and the mark follows
an NPC that walks. The quest the player picks in the Pip-Boy is the active one, else the
newest running.

**Windows** `p:window{id, title, text, list = {...}, buttons = {"ok", {id=, label=}},
input = "hint", on = fn(p, button, selected, input)}`: drawn by the player's game with its
own widgets (Up/Down a line, Left/Right a button, Enter, Esc closes as `close`). A press
closes the window. `selected` is the list's line picked, counted from 1 (`list[selected]`),
nil for a window without a list.

**World** `nvf.world.terminal(reference)` (a placed terminal, by Editor ID: its use no
longer opens its own screen but is heard as `activate`, within the player's reach),
`nvf.world.use(reference)` (a placed switch, door, container, terminal: its use is heard as
`use`, and it does what it does all the same; below), `nvf.world.has_item(edid)` (whether the
server's data have such an item; nil in the first moments, while that is not known),
`nvf.world.spawn(form, count, place, tag?)`, `despawn(tag)`, `alive(tag)`,
`reset_cell(cell)` (below), `lock(reference, level)`,
`unlock(reference)`, `respawn(reference)`, `run(line, p?)`, `hour()`, `days()`;
`nvf.events.list()`, `status(name)` (`never`, `running`, `passed`, `finished`), `count(name)`,
`open(name)`, `close(name)`; `nvf.chat.broadcast(text, from?)`,
`notify_all(text)`, `admins(text)`.

**Tagged spawns** `nvf.world.spawn("NVCrGoldenGecko", 3, "MPFarm01Spawn1", "wave1")` remembers what
it made under the package's tag `wave1` (kept in the database: a restart still knows them;
256 a tag). `nvf.world.alive("wave1")` is how many of them live, counted by the server about
once a second (`nil` for a tag that holds nothing, or whose spawn the server has not counted
yet); a `kill`'s victim carries its `tag`; `nvf.world.despawn("wave1")` takes them all from
the world, alive or dead. `nvf.world.manner("wave1", {level = 12, health = 400, keeps = true,
route = {spot, spot}, wait = 20})` says what those of the tag are like from now on, all of it at
once (what is left out is as their record has it): their level, their full health whatever
`npc-health` is, that nobody gets what they have, and the spots (`{cell =, x =, y =, z =}`, 64 at
most) they walk between, `wait` seconds at each, round and round. A route needs an actor whose
package is near its editor location. `nvf.world.reset_cell("MPFarm01")` brings back, now, everything of
that cell with a respawn clock running: emptied containers, taken items, the dead placed
there; and takes away what was left lying there: dropped items, bodies, dead players' bags. A worldspace's Editor ID resets every cell of its grid.

**Things used** `nvf.world.use("MyFuseBox")`, or `nvf.world.use("FalloutNV.esm:123456")` for one
with no Editor ID (its plugin, and its number there in six hexadecimal digits): from then on
`nvf.on("use", function(p, what) ... end)` hears each time a player uses it by hand within reach:
`what.reference`, and `what.name`, the name it was given in lower case. What the package spawned
under a tag is heard with no naming, with `what.tag`. A locked thing is heard once it opens. The
hand is the player's game's word, and the server checks who and how far: 600 units. 1024 names a
package; a place that takes a reference's Editor ID takes this form too.

**Where things are** `nvf.world.where("TrudyRef")`: a placed reference as it stands now
(`name`, `cell`, `cell_name`, `interior`, `pos`, and `there`: in the world, enabled and not
dead); `nil` until the server has looked it up, about a second after the first ask, `false`
for a name that is no placed reference. `nvf.world.way(a, b)`: game units straight from one to
the other, or to the load door that starts the way there; `false` when no way leads there.
`p:distance("TrudyRef")`: the player's distance to it, `nil` when they are in different places.
256 names a package.

**Loot** `nvf.world.fill("MPWare01Loot", "ware-ammo-1")`: every placed container whose Editor ID
begins so is emptied and given a roll of that preset of the loot file, now. A third argument,
a cell's or a worldspace's Editor ID, keeps it to the containers there; with it the first may be
`""`, for every container of that place. `nvf.world.stock("box1", "ware-ammo-1", 60, true)`: the
containers spawned under the tag `box1` are filled by that preset from now on, again 60 real
minutes after something was first taken out or laid in (0: never), and at once with the last
argument. The clock runs over a restart. A tag with no container in the world: `action_done` says so.

**Quests** `nvf.quests.rule(edid, {cooldown = seconds, per = "player"|"server",
min_players = n, message = "... {time}"})`: the server's game holds a start of that quest to
the rule (its starts' times kept across restarts); `start(edid)`, `stage(edid, n)`,
`participant(edid, p)`. Quests themselves stay in the GECK; a rule names them by Editor ID.

**Kept timers** `p:timer(name, seconds, data?)` sets a timer of the player's character,
`nvf.timer(name, seconds, data?)` one of the server's own; `seconds` nil takes it away,
`p:timer_left(name)` / `nvf.timer_left(name)` is the seconds left (nil: none). They run
by the real clock and are kept in the database, so they outlast a leave and a restart
(`nvf.after` and `nvf.every` do not). When one is due the package hears
`nvf.on("timer", function(p, name, data) ... end)`, `p` nil for the server's own; a
player's timer that came due while its character was away runs when it plays again. A
timer set again under the same name starts over. 32 a character and 32 of the server's
own, a package; a year at most.

**Dialogue** `nvf.dialogue.gate(topic, function(p, npc) ... end)`: the topic (a DIAL's
Editor ID in the server's plugin) is in a player's list of choices only while the function
answers true, on top of the topic's own GECK conditions (permission `quests`). The server
asks when a talk starts and four times a second while it lasts, so the function only
reads (it runs as a hook: no actions, 5 ms). `nvf.dialogue.on(topic, function(p, npc)
... end)` hears the topic chosen; check there again before paying out. `npc` is the actor
spoken with: `reference`, `base`, `edid`, `name`. The first line an actor says (its
greeting) is not a choice and cannot be gated.

```lua
nvf.dialogue.gate("MPBusterSmokesDone", function(p, npc) return p:count("CigarettePack") >= 3 end)
nvf.dialogue.on("MPBusterSmokesDone", function(p, npc)
  if p:count("CigarettePack") < 3 then return end
  p:take("CigarettePack", 3, "Buster's smokes")
  p:give("Caps001", 30, "Buster's smokes")
end)
```

**Store** `nvf.store.get(key)`, `set(key, value)` (`nil` deletes; numbers, text, tables;
64 KB a value), `keys(prefix?)`: kept in the server's database, by package.

**Variables** `p:vars()` is the character's own variables, `p:vars("MPTraderBuster")` its
variables with that NPC (any name: an Editor ID is the custom), `p:party_vars()` its
party's, shared by the members (in no party: its own; they last until the server's
restart). Read `v.hides`, write `v.hides = 3` (`nil` deletes), `v()` lists the names, `#v`
counts them; 64 names a scope, values as the store's. They belong to the package, are kept
by character (so they are there after the player left and came back, and after a restart)
and never show in `nvf.store`:

```lua
local met = p:vars("MPTraderBuster")
if not met.known then met.known = true p:tell("Buster nods at a new face.") end
local v = p:vars()
v.hides = (v.hides or 0) + 1
```

**Other** `nvf.config`, `nvf.package`, `nvf.log(...)`, `nvf.warn(...)`, `print(...)`,
`nvf.time.real()`, `uptime()`, `game_hour()`, `game_days()`.

## Quests and farms (the `quests` package)

Each thing the package runs is a file of its own; `package.toml` says only whether it runs
and in which language (`lang`). It is off (`enabled = false`) until its dialogue's plugin is on
the server.

| Folder | What is in it |
|---|---|
| `quests\quests\` | a `.toml` file a quest, in folders of your choice (`quests\goodsprings\gecko_hides.toml`); a `.luau` file there is a quest written in Lua (`quest.define`, below) |
| `quests\npcs\` | who gives and takes them, a file each; one with a `[body]` is made in the editor and put in the world by the server ("NPCs of your own", below) |
| `quests\items\` | the items made in the editor, a file each ("Items of your own", below) |
| `quests\farms\` | a file a farm |
| `quests\board\` | the notice board: `board.toml`, `courier.toml`, `bring.toml`, `warehouses.toml` |
| `quests\points\` | places an admin marked in the game, a file each: `/point` writes them ("Points", below) |
| `quests\places\` | the places of closed dungeons, a file each: the editor's ("A closed dungeon", below) |
| `quests\chests\` | the containers put into the world in the editor, a file each ("Containers", below) |
| `quests\lib\` | the code: `quest.luau`, `terms.luau`, `graph.luau`, `people.luau`, `chests.luau`, `farm.luau`, `dungeon.luau`, `board.luau` |

A file whose name begins with `_` is not read. `retired.toml` lists the quests taken out: what
a character still has of one is forgotten. Rows of the older layout still work in
`package.toml` (`[[config.quests]]`, `[config.givers.<key>]`, `[[config.farms]]`,
`[config.notice]`, `[config.boards.<key>]`): a file wins over a row for a quest or a giver, a
row over a file for a farm and the notice board.

**The editor.** `nvf-editor.exe`, beside `nvf-server.exe`, is a window with a form for each
quest: bring, deliver, kill or talk; who gives it, the goal, the terms, the pay and the lines
in both languages, the NPCs, creatures and items picked from the game's own data. It writes the
files of `quests\`, `npcs\` and `items\` and says what is wrong before the server would. Turn the package on
in its Settings. After a save `lua reload quests` is enough: the server reads what is said from
the same files, in its own language, and sends each player the words of its talk, so new lines
need no plugin and no restart. Only NPCs and items of your own are records of a plugin,
`home-server\mods\OnlineQuests.esp`, and wait for a restart; without one there is no such file.

A server whose server.toml has a `plugins` line loads what that line names and nothing else:
with NPCs or items of your own write `OnlineQuests.esp` at its end (or in place of
`OnlineQuestsSample.esp`, where it stood).
The editor says so while the name is missing, and offers the NPCs, creatures and items of the
plugins named there.

Several authors: each quest says who changed it last. An author without the server's folder
keeps the quests beside the editor and sends them with Export; whoever has the server takes
them in with Import. Two who save in the same folder keep each other's work: a file another
changed meanwhile is written only after the choice between the two.

**The Server tab: loot, merchants, events, safe zones, respawn and capture points.** A form for each row of
the files server.toml names (`loot`, `vendors`, `events`, `safe-zones`, `spawn-points`,
`captures`); a kind it names no file for is grey, with the line to add. The comments and the order of a file stay,
and only what was changed in the form is written. A safe zone or a respawn point may stand on a
point of the World tab. A capture point is put there whole, "+ Capture point": a click for its
terminal, a click for its chest, then the zone's edge dragged; the server makes both itself, with
no plugin and no restart. Publish sends the rules with the quests, and they work at once. After a
save beside the server, or a change by hand, type `rules reload` in the server's window: a file
with a mistake is not taken, the rules before it go on. A list that server.toml leaves empty
(`loot = ''`) is nobody's to change from the editor: that is how to keep one for yourself.

**Publish: authors on their own computers.** Each author has a key of their own; nothing is
carried by hand and nobody gets the server's `update-key`.

1. In the server's console: `quests add Anna`. The key is in `quest-authors.toml`, beside this
   scripts folder (`server\quest-authors.toml`); give it to Anna alone. `quests` lists the
   authors, `quests remove Anna` takes the key back at once, `quests restarts Anna on` lets Anna
   have the server restart for new NPCs and items of your own (off at first).
2. Anna writes the server's address, as players join it, and the key in the editor's Settings.
   The server's quests come into a copy beside the editor (`quests-editor\<address>`), and Save
   keeps the work there.
3. **Publish** first brings in what others have published, asks where both changed the same, shows
   the list of what goes, and sends it. It is there for the players at once, new lines too; a
   talk under way whose line was taken out ends. NPCs and items of your own that are new or changed
   are in the plugin, which waits for the server's next start: the players' games fetch it as they join.

It goes over the server's HTTP port (the game's port + 1, the one the launcher uses), which must be open. The
server checks everything again and writes the files and the plugin itself; an author can put
nothing but quests, their NPCs and items and the rules below there. Once the server has a `quests\quests` folder, a new
build put with `nvfo-publish.exe` adds no quests or NPCs to it.

**Quests of steps and dialogues, drawn as nodes.** In the editor, "+ New" offers a quest of steps
or a dialogue; "Turn into nodes" makes one of a simple quest. The diagram's nodes:

| Node | What it is |
|---|---|
| Talk | an NPC's words and up to 8 answers of the player, each leading to a node or ending the talk |
| Bring | have so many of an item (an answer later on takes them) |
| Kill | so many of the world's creatures, or of those who appear at a point for this player alone |
| Go to a point | come near a marked place |
| Ending | the quest is done, with a reward of its own (caps, XP, items, perks) |

A wire is drawn with the mouse from an answer or a goal to the node it leads to; let go over an
empty place it offers a new node. An answer may ask for a skill or an attribute, a level, a
quest done, items; it may take and give items and pay caps and XP. **Try it** goes through the
diagram as a player would. The quest is taken when an answer leads to a goal, to another NPC or to an ending;
a diagram that never does is a plain dialogue, which keeps nothing. A character's place in a
quest outlasts a leave and a restart; the Pip-Boy shows the steps behind and the one under way.

**Points.** An admin stands at the place in the game and types `/point <name>` in the chat; the same
name again moves it. `/points` lists them, `/point remove <name>` takes one away (not while a
quest or an NPC of your own uses it). In the server's console: `points`, `point <player> <name>`, `point remove <name>`. The editor offers them
once it has taken the quests from the server again. An interior with no Editor ID cannot be marked.

**NPCs of your own.** "+ New", "An NPC of your own" in the editor: choose the game's NPC it looks
like, then its name, clothes, weapon and things (none: as that NPC), the point it stands at,
whether it walks about, how it takes an attack, whether it can be killed and how soon it is
back, and its greeting. It gives and takes quests as any other. Its record is in
`OnlineQuests.esp`, so a new one is in the world after the server's next restart; one moved to
another point goes there at once. The server keeps one of each (`lib/people.luau`, the tag
`npc:<key>`); the fields of `[body]`: `crates/nvf-quests/src/model.rs`.

**Items of your own.** "+ New", "An item of your own (a quest item)" in the editor, or "+ An item of
your own" where a quest, an answer or an NPC takes an item: choose the item of the game it looks
like, then its name in both languages, its value and weight. "Quest item" is on at first: the
player can then neither drop, sell nor trade it, nor lose it by dying, and gives it up only to the
quest that takes it; without it the item is a thing like any other. A quest hands it out and asks
for it as any item: what to bring, what an answer or a used thing takes and gives, the pay; an NPC
of your own may carry it. Its record is in `OnlineQuests.esp` under the Editor ID `MPEItem_<id>`,
so it is in the game after the server's next restart; until then a quest that needs it is not
offered, and the log says so. A file each, `quests\items\<id>.toml`; its fields:
`crates/nvf-quests/src/items.rs`.

**Containers.** "+ Container" on the editor's page "World": click where it stands, choose which
container of the game (or of a plugin) it is, then on the right its loot preset, one of the
server's loot file (the page "Server" has them), and after how many minutes it is filled again.
The time is real and runs from the moment something was taken out or put in; when it is over,
what is in it goes and the preset is rolled anew. 0 minutes: it is filled once. No preset: it
has what the game puts in such a container, once. There is no plugin and no restart. One moved,
turned or made of another container is put there anew, with new loot; one with another preset is
filled from it at once; one taken away in the editor goes with what is in it. A file each,
`quests\chests\<id>.toml` (`lib/chests.luau`, the tag `chest:<id>`):

```toml
id = "crate_by_the_gate"
name = "Crate by the gate"      # for the authors; players see the game's name of it
point = "crate_by_the_gate"     # points\<id>.toml
loot = "trails"                 # a preset of the loot file
refill = 60                     # minutes, 0 to 43200

[like]
edid = "MyCrate"                # the Editor ID of the container it is
plugin = "FalloutNV.esm"
form = 0                        # filled in by the editor: its number in that plugin
```

**A quest** is a variable of the character and a template that moves it:

```lua
quest.define({
  id = "gecko_hunt", name = "Gecko hunt", kind = "kill",
  match = "gecko", count = 8, party = true,
  offer = "MPQGeckoHuntOffer", done = "MPQGeckoHuntDone",
  need = { quest.level(2), quest.done("gecko_hides") },
  reward = { caps = 80, xp = 150, items = { { "Stimpak", 2 } }, perks = { "Toughness" } },
  cooldown = 1800,
})
```

| Kind | The goal | At the end |
|---|---|---|
| `fetch` | hold `count` of `item` | the items are taken |
| `deliver` | the same; the items are given at the start | the items are taken (`done` is the receiver's topic) |
| `kill` | `count` kills of `target` (an Editor ID or a list), of any creature whose Editor ID has `match` in it (a part or a list: `"gecko"` is every form of gecko), or of spawns tagged `tag`; `party = true` counts for the party's members in the cell | |
| `talk` | choose the topic `to` | without `done`, that ends it |

**Who may take it, and when again** (the editor's "Who may take it"; `lib/terms.luau`), for a
quest of any kind:

| Field | |
|---|---|
| `level = 5`, `after = "gecko_hides"` | the least level; a quest done before (once) |
| `faction = "*"` | only for members of a faction the players founded; a name in place of `*`: of that one |
| `cooldown = 3600` | seconds before it can be taken again; left out: once for a character |
| `cooldown_shared = true` | the cooldown is the whole server's: one player or party takes the quest and nobody else can until it is over; it begins anew when the quest is done, and ends when all who took it give it up. Without it the cooldown is each player's own, from the end of the quest |
| `group = true`, `group_min = 2` | a quest for a party, of so many players at least (1: alone too) |

A party's quest is taken by one and had by every member near (in its cell, or within 8192 units
in the same world) who may take it; the others are told why not. Those near each other share
how it goes: kills, a talk and a step of a diagram count for all, the items are looked for
with, and taken from, all of them, and as one turns it in each whose goal is met gets the whole
reward. The parcel of a delivery, and a thing an answer gives, go to the one who took or
answered. A player who asks for work and cannot have it for want of a party or a faction, or
because others took it, is told so once every two minutes. `quest reset` clears a shared
cooldown too.

A quest of steps has `kind = "graph"`, `start` and `nodes`; its file is the editor's to write
(the fields: `crates/nvf-quests/src/graph.rs`). A step of `kind = "use"` is met once the player has
used each of its `uses`: a placed `thing`, or one `like` a record that the server keeps at a
`point`. It asks for what an answer may (`level`, `skill` with `skill_min`, `after`, `has`), each
thing used takes `take` and gives `give`, and who does not meet it reads `refuse`.

`offer` and `done` are dialogue topics, the editor's or a plugin's (DIAL Editor IDs): `offer` is among a
player's choices while the quest can be taken, `done` while its goal is met; choosing them
starts and pays. Without topics, `quest.start(p, id)`, `quest.finish(p, id)`,
`quest.drop(p, id)` do the same from a window or a command (`false, why` when refused);
`quest.state(p, id)` is `none`, `taken`, `ready`, `done` or `wait`. Conditions (`need`):
`quest.level(n)`, `faction(name)`, `has(item, n)`, `lacks(item)`, `done(id)`, `taken(id)`, `never(id)`,
`var(name, op, value)`, `pair_var(npc, name, op, value)`, `night()`, `day()`, `in_party()`,
`all(...)`, `any(...)`, `no(c)`, or any `function(p) return ok, why end`. `reward` is a table
or a function of the player; `on_start(p)` and `on_done(p)` run anything else; `cooldown`
(seconds) makes it repeatable. `/quests` lists a player's quests; admins have
`/quest start|finish|drop|reset <id> <player>`.

**In the Pip-Boy.** Every 2 s the module sends each player in the world its quests
(`p:journal`, below) when they changed, and once more after a log-in: DATA, Quests lists
them with the game's own. A taken quest is under way with its goal and count ("kill 6 x
coyote (1 of 6)"), then "Go back for your reward" once the goal is met; a quest turned in is
completed (while its cooldown runs, for a repeatable one). A farm run, or a farm's reward
owed, is listed too (`quest.pipboy_part(farm.pipboy)` in `main.luau`; another module adds
its own the same way: `quest.pipboy_part(function(p) return { ... } end)`).

**Quests to start with.** Six that can be taken again and again, of two people of
Goodsprings: Sunny Smiles (ten gecko hides, two gecko eggs, five pieces of coyote meat) and
Easy Pete (five pieces of scrap metal, six pieces of gecko meat, six mantis forelegs). All of
them, and the board's jobs, are paid for what is brought, not for kills. A quest's `giver`
names a file of `npcs\`: `name`, where the player is told to take the goods, and `status`, a
topic of that NPC listed once one of its quests is taken or waiting, which tells how they stand
(a giver with no topic to offer closes the conversation after its greeting).

The plugin of the NPCs and items of your own is written by a save of the editor; so does

```
nvf-editor --write <server>/scripts/quests <server's mods folder>/OnlineQuests.esp [en|ru]
```

The players' games fetch it from the server.

**A job board** gives quests no NPC's topic gives. A quest's `board` names one of
`[config.boards.<key>]` (`terminal`: a placed terminal's Editor ID, `name`: the window's
title; `topic`: a topic of an NPC's dialogue that opens the same window, so an NPC can be
the board); the terminal's use opens a window with that board's jobs, each with what it asks,
what it pays and its state for the reader, and the buttons Take, Turn in and Drop. With `jobs_command =
true` (off as shipped), `/jobs` opens every board's jobs anywhere, for a server with no board
placed. No such board is shipped: the owner's is the notice board below. A `kill` job can name
its creatures by their shown names (`names = ["Giant Mantis", ...]`), so every base of the
creature counts; `item_name` and `target_name` are the words the board shows for an Editor ID;
`name_ru` and the like are used with `lang = "ru"`.

**The notice board** (`lib/board.luau`, the files of `board\`) is one terminal with five kinds of
work. A player has one of them at a time, and taking any holds the whole board for that
player for `cooldown` seconds (an hour), finished, lost or given up alike.

| Line | What it is |
|---|---|
| Courier | a parcel for an NPC of `recipients`, by a time. An order a difficulty (`courier`: its level, how far, how fast, its pay and more for each km), drawn by the character and the hour. The parcel is an item: it falls with the rest when its bearer dies. Handed over by coming within `reach` of the NPC, and paid there |
| Warehouse | a kind (`kinds`) and a difficulty (`tiers`): the taker and its party beside it are moved into a free one of `places`, among the tier's enemies, its containers filled from the kind's loot preset of that tier; paid as the last enemy dies |
| Meat, Hide | `count` of a creature's `item`; one row an hour (`rotate`), the same for every player |
| Rare item | the same, of `rare` |
| Closed dungeons | the quests of the kind `dungeon` that are `board = true` (below); the line is there while there are any. Taken here, one holds the board like the rest, on top of its own cooldown; taken from an NPC it does not |

What a taken job asks and pays stays as it was when the hour turns. `/board free <player>`
(admins) ends a player's wait, `/board show <player>` reads it. A warehouse needs a place in a
plugin: an interior cell nobody else can walk into, a marker to come in at (`enter`),
markers for the enemies (`spawns`), a navmesh, and containers whose Editor IDs begin with
`loot`; `doors` are terminals with a door's model that lead out. With no exit marker each taker comes out where it stood. Every kind of loot uses the
same places; more places are more parties at once. While none of them is in a plugin the
board says that no warehouse is open.

The shipped places are those of `OnlineWarehouse.esp`, which each server's owner makes from
their own game: closed copies of interior cells with those markers and containers, and the
courier's parcel (`MPParcel`; without the plugin the plain item `parcel_else` is used).

```
python tools/online/make_warehouse.py <Data> --list warehouse storage
python tools/online/make_warehouse.py <Data> <folder> --place MPWare01=FreesideVanGraffWarehouse --place MPWare02=1ENeonSignFactory
```

Put it in the server's NVForever home `mods` folder. It is made of the game's data: do not
hand it out with NVForever.

**A farm** is a closed cell one player or one party clears of animals, busy for everyone
else meanwhile (the server has no instances: it is one cell, taken in turn):

```toml
# farms\goodsprings.toml
id = "goodsprings"
cell = "MPFarm01"            # the closed cell
enter = "MPFarm01Enter"      # a marker inside
exit = "MPFarm01Exit"        # a marker beside the giver
spawns = ["MPFarm01Spawn1", "MPFarm01Spawn2"]
board = "MPFarmBoardGoodsprings"   # a terminal; and/or the giver's topics offer, done
# A farm under the sky names `world = "<worldspace>"` in place of `cell`: all of it is closed.
animals = { min = 9, max = 12 }    # a tier may say its own `animals`, and `packs` (lists of forms, one drawn a run)
tiers = [ { level = 1, forms = ["NVCrGecko"], caps = 100, xp = 150 },
          { level = 8, forms = ["NVCrGoldenGecko"], caps = 250, xp = 400 } ]
limit = 1800    # seconds to clear and loot it
rest = 300      # before it is free again
cooldown = 3600 # before a player who cleared one takes any farm again
offline = 300   # with no taker inside: lost
party = 4
```

Taken at its board (or by its `offer` topic), the taker and its party's members standing in
the same cell are moved to `enter` and as many animals of the tier as `animals` says (by the highest level
among them) appear at the markers. Anyone else who comes into the cell is put out at `exit`.
With no animal alive each taker is owed the tier's caps and XP, paid at the board (or by the
`done` topic); they may loot until the limit. When all have left (`/farm leave`), or at the
limit, the animals' bodies go, the cell's containers and items are reset and the farm rests.
It is lost, with nothing owed, when the limit comes first, when every taker has died, or
when none has been inside for `offline` seconds; a farm lost has no `cooldown`, only the
farm's own `rest`. A restart closes a run under way; reading the package again (a Publish of the
editor, `lua reload quests`) does not: the run goes on, with its time and its enemies. `/farm`
shows the farms; admins have `/farm take <id>` and `/farm reset <id>`.

In the plugin a farm needs: an interior cell with no way in but the script's (a door out is
fine), the three kinds of markers with Editor IDs, containers and loose items for the loot
(the reset brings them back), and a terminal for the board or the giver's two topics.
A farm under the sky is a worldspace of its own (`world`): a marker to come in at, the
animals' markers, a navmesh (animals do not walk without one), and no door in from the
world. A farm whose `board` is a job board's terminal is behind the Farms button of that
board's window. Empty containers named alike are filled by a loot preset
(`economy/loot.toml`'s `[farm]`, `containers = ['MPFarm02Loot']`).

**A closed dungeon** is a quest of the kind `dungeon`, made in the editor (its kind "Closed
dungeon"; the place on the tab World): who takes it, or its party, is moved into a place that is
free, nobody else may come in, and it is done as the last enemy falls. It is taken in a talk
with its `giver` (the topic `offer`), at the notice board (`board = true`), or both. The terms
are any quest's; the cooldown runs from the taking, for a dungeon lost too, and anew from the reward, and one to be done
once that was lost can be tried again after 15 minutes. With `done` the reward is at the
giver's; without it is paid at once.

```toml
# quests\cellar_job.toml, besides what every quest has
kind = "dungeon"
[dungeon]
places = ["cellar"]   # files of places\; a free one is taken
board = true
choose = true         # the taker picks the difficulty; else it is by the level
limit = 1800          # seconds to clear it
offline = 300         # with none of them inside: lost
party = 4             # so many go in at most, when `group = true`
[[dungeon.tiers]]
name = { en = "Easy", ru = "Лёгкая" }
level = 1
min = 6
max = 8
packs = [["NVCrGecko"], ["CrCoyote"]]   # one of these groups a run
loot = "ware-ammo-1"                    # a preset of the loot file; left out: as the place has it
caps = 200
xp = 300

# places\cellar.toml
id = "cellar"
name = "The old cellar"
cell = "MyCellar"            # an interior, or a worldspace: all of it is closed meanwhile
enter = "cellar_in"          # a file of points\, or "ref:<a marker's Editor ID>"
exit = "cellar_yard"         # outside; left out: where each took it
leave = "cellar_back"        # inside, what one comes up to to leave; left out, with no doors: the entrance
spawns = ["cellar_1", "ref:MyCellarSpawn02"]
doors = ["MyCellarExit01"]   # terminals with a door's model: used, they lead out
loot = "MyCellarLoot"        # how the containers' Editor IDs begin; left out: all of the cell's
rest = 300
```

A place needs a navmesh, as a farm does, and is better a cell no door leads to: a stranger who
is in it is put out at `exit`, and without one stays (the log says so).

## The examples

- `daily-reward`: caps and an item once every 20 h of real time, by character; `/daily`.
- `bounty`: `/bounty` lists the heads that have a price, `/bounty <player> <caps>` puts caps on
  one, here or away (from what the player carries, then its account; `fee` percent are the
  server's). Whoever kills that player has them on its bank account; not one of the victim's
  faction or party, and not in the arena. Nobody in `days`: they go back. Admins:
  `/bounty clear <player>`. Needs `pvp = 'on'`.
- `online`: `/online` shows who is on, their levels and places, in a window.
- `quests`: the quests and farms above (off until its Editor IDs are the plugin's).
- `arena`: the PvP arena of MPPvPArena.esp (its cell `MPArena`; `pvp = 'on'` in
  server.toml). Its terminal (`terminal`, a placed terminal's Editor ID) or `/arena` inside
  it opens the queues: 1x1, 2x2, 3x3. A full queue starts a match: each fighter picks a kit
  (energy weapons, unarmed, melee, guns: `[config.presets.*]`), the teams go to their ends
  with it; the fallen come back on the stands at once and keep what they carry; the last
  team standing wins caps; the kits are then taken back (a fighter who left gives them back
  at its next log-in). Inside the arena only a match's opponents hurt one another;
  `/arena leave`, `/arena top`, and for admins `/arena open|close|stop`.
