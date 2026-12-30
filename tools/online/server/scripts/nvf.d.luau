--!strict
-- Types of the NVForever server's Lua API (README.md beside this file;
-- docs/design/online-server.md §26.63), for an editor with Luau's language server.

export type Pos = { x: number, y: number, z: number }

-- A scope's variables (`p:vars()`, `p:vars(npc)`, `p:party_vars()`): numbers, text, booleans
-- and tables, 64 names a scope, kept in the server's database with the package's store.
export type Vars = { [string]: any }
-- An actor of the world: the reference's and its base's ids, the base's Editor ID and the name it
-- is shown by (its Editor ID when it has none).
export type Actor = { reference: number, base: number, edid: string, name: string }

export type Player = {
	name: string,
	character_id: string,
	-- Its character's number, the same while it is away; nil before it is loaded.
	id: number?,
	session: number,
	valid: boolean,
	account: string?,
	slot: number?,
	is_admin: boolean?,
	ready: boolean?,
	level: number?,
	xp: number?,
	hp: number?,
	hp_max: number?,
	dead: boolean?,
	cell: string?,
	cell_name: string?,
	-- An interior cell's Editor ID, or the worldspace's outdoors: a Spot's `cell`.
	place: string?,
	interior: boolean?,
	pos: Pos?,
	-- The players' faction it is of, by name; nil: of none.
	faction: string?,
	faction_rank: ("Leader" | "Officer" | "Member")?,
	party: number?,
	party_leader: boolean,
	party_members: (self: Player) -> { Player },
	-- Variables kept by character: its own, or its with an NPC (or any thing) named.
	-- `v.name` reads, `v.name = value` writes (nil deletes), `v()` lists the names.
	vars: (self: Player, with: string?) -> Vars,
	-- A timer kept across a leave and a restart: the package hears `timer(p, name, data)`
	-- once it is due and the character plays. `seconds` nil takes it away.
	timer: (self: Player, name: string, seconds: number?, data: any?) -> (),
	timer_left: (self: Player, name: string) -> number?,
	-- Its party's variables (in no party: its own, apart from `vars()`); gone at a restart.
	party_vars: (self: Player) -> Vars?,
	inventory: (self: Player) -> { [string]: number }?,
	count: (self: Player, item: string) -> number?,
	-- A skill or an attribute ("Speech", "Strength"): known while the player talks with an
	-- actor, else nil.
	av: (self: Player, name: string) -> number?,
	-- Game units to a placed reference or a spot: nil when it is in another place, not in
	-- the world, or (a reference) not looked up yet (as `nvf.world.where`).
	distance: (self: Player, to: string | Spot) -> number?,
	tell: (self: Player, text: string) -> number?,
	notify: (self: Player, text: string) -> number?,
	kick: (self: Player, why: string?) -> number?,
	give: (self: Player, item: string, count: number?, why: string?) -> number?,
	take: (self: Player, item: string, count: number?, why: string?) -> number?,
	-- All of it or nothing; `on` hears what came of it.
	exchange: (self: Player, what: Exchange, on: Answer?) -> number?,
	-- Whether it stands in one of the package's zones (`nvf.zones.add`).
	in_zone: (self: Player, zone: string) -> boolean,
	teleport: (self: Player, to: Place) -> number?,
	respawn_rule: (self: Player, rule: RespawnRule?) -> number?,
	equip: (self: Player, item: string) -> number?,
	reward: (self: Player, xp: number?, caps: number?) -> number?,
	-- One rank more of a perk or a trait, by its Editor ID.
	perk: (self: Player, perk: string) -> number?,
	heal: (self: Player, amount: number?) -> number?,
	kill: (self: Player) -> number?,
	set_av: (self: Player, av: string, value: number) -> number?,
	window: (self: Player, spec: Window) -> number?,
	close_window: (self: Player, id: string) -> number?,
	journal: (self: Player, quests: { JournalQuest }) -> number?,
}

-- A quest in the player's Pip-Boy (`p:journal`): an objective is words or {text=, done=, at=}.
-- `at`: where it is, marked on the maps and the compass while it is to do: a spawn's place, a
-- spot with the `tag` of the package's spawn there, or an NPC's Editor ID.
export type JournalQuest = {
	id: string,
	name: string?,
	text: string?,
	state: ("running" | "completed" | "failed")?,
	objectives: { string | { text: string, done: boolean?, at: (Place | { npc: string } | { tag: string, cell: string, x: number, y: number, z: number })? } }?,
}

-- `there`: in the world, enabled and not dead.
export type Whereabouts = { name: string, cell: string, cell_name: string, interior: boolean, there: boolean, pos: Pos }

-- `cell`: a cell's Editor ID, or a worldspace's for a spot outdoors. Degrees; `lean_x`, `lean_y`: a spawned
-- thing's turn about the world's x and y, not an actor's.
export type Spot = { cell: string, x: number, y: number, z: number, yaw: number?, lean_x: number?, lean_y: number? }
export type Place = Player | string | Spot
-- What a tag's spawns are like; left out: as their record has it. `route`: two spots or more.
export type Manner = { level: number?, health: number?, keeps: boolean?, route: { string | Spot }?, wait: number? }
export type RespawnRule = { at: Place | { Place }, wait: number?, keep: boolean? }

export type Answer = (ok: boolean, why: string) -> ()
-- An item's Editor ID and how many: { "Stimpak", 2 } or { item = "Stimpak", count = 2 }.
export type Line = { any } | { item: string, count: number? }
-- What a player gives and gets. `bank`: caps onto its account, below 0 off it. `vars`, `clear`,
-- `timers`: its variables and kept timers; `store`, `forget`: the package's own rows. Refused
-- when one of those is no longer as it was at the ask.
export type Exchange = {
	take: { Line }?,
	give: { Line }?,
	caps: number?,
	xp: number?,
	perks: { string }?,
	bank: number?,
	vars: { [string]: any }?,
	clear: { string }?,
	timers: { [string]: number }?,
	store: { [string]: any }?,
	forget: { string }?,
	why: string?,
}
-- What waits for a character until it plays (`nvf.gift`); `note`: words on its screen then.
export type Gift = { give: { Line }?, caps: number?, xp: number?, perks: { string }?, note: string?, why: string? }
-- A character the server keeps; `player` while it is here.
export type Character = { id: number, name: string, faction: string?, player: Player? }
export type Member = { id: number, name: string, rank: string, player: Player? }
export type Faction = { name: string, founded: number, treasury: number, strength: number, captures: number, rivals_killed: number, loners_killed: number, points: { string }, members: { Member } }
export type CapturePoint = { id: string, name: string, owner: string?, capturing: string? }
-- `casino_bet`'s and `casino_win`'s: what comes back for the stake is `won`.
export type Bet = { game: string, against: "casino" | "house" | "npc" | "players", item: string, stake: number, won: number?, place: string? }

-- `use`'s: `name` as it was given to `nvf.world.use`, in lower case; `tag` of the package's own spawn.
export type Used = { reference: number, name: string?, tag: string? }

export type Button = string | { id: string, label: string? }

export type Window = {
	id: string?,
	title: string?,
	text: string?,
	list: { string }?,
	buttons: { Button }?,
	input: string?,
	-- selected: the list's line picked, from 1 (list[selected]); nil without a list.
	on: ((p: Player, button: string, selected: number?, input: string?) -> ())?,
}

export type Victim = { reference: number, base: number, edid: string, name: string }

export type QuestRule = { cooldown: number?, per: ("player" | "server")?, min_players: number?, message: string? }

declare nvf: {
	version: string,
	package: string,
	config: { [string]: any },
	-- A TOML file of the package's own folder ("quests/goodsprings/gecko_hides", no
	-- extension); nil when there is none, an error when it cannot be read.
	toml: (path: string) -> { [string]: any }?,
	-- The files with an extension ("toml" left out) in a folder of the package's and three
	-- levels below it, in name order, without the extension; one beginning with _ is not read.
	files: (folder: string, ext: string?) -> { string },
	on: (name: string, fn: (...any) -> ()) -> (),
	hook: (name: string, fn: (...any) -> any) -> (),
	command: (name: string, a: { admin: boolean?, help: string? } | ((p: Player?, args: { string }, line: string) -> ()), b: ((p: Player?, args: { string }, line: string) -> ())?) -> (),
	after: (seconds: number, fn: () -> ()) -> number,
	every: (seconds: number, fn: () -> ()) -> number,
	at: (game_hour: number, fn: () -> ()) -> number,
	cancel: (id: number) -> boolean,
	log: (...any) -> (),
	warn: (...any) -> (),
	-- Several parts, all or nothing: `player` with an Exchange's fields, `account` with `bank`,
	-- `faction` with `treasury`, or `store` and `forget` alone.
	exchange: (parts: { any }, why: string?, on: Answer?) -> number,
	-- Kept until the character plays, then given once.
	gift: (who: Player | number, what: Gift) -> (),
	characters: { get: (who: string | number | Player) -> Character? },
	-- Caps on accounts, here or away (permission `bank`); below 0: off it.
	bank: {
		balance: (who: Player | number) -> number,
		add: (who: Player | number, caps: number, why: string?, on: Answer?) -> number,
		transfer: (from: Player | number, to: Player | number, caps: number, why: string?, on: Answer?) -> number,
	},
	factions: {
		list: () -> { Faction },
		get: (name: string) -> Faction?,
		of: (who: Player | number) -> Faction?,
		tell: (name: string, text: string) -> number,
		treasury: (name: string, caps: number, why: string?, on: Answer?) -> number,
	},
	captures: { list: () -> { CapturePoint } },
	-- Areas of the package's own: "cell:<Editor ID>", "<reference> [radius]", "point:<id>
	-- [radius]" or a spot with a radius. `players`: nil until the server has found it.
	zones: {
		add: (id: string, at: string | { cell: string, x: number, y: number, z: number, radius: number }) -> (),
		remove: (id: string) -> boolean,
		players: (id: string) -> { Player }?,
	},
	players: {
		all: () -> { Player },
		count: () -> number,
		max: () -> number,
		get: (name: string) -> Player?,
		by_character: (id: string) -> Player?,
	},
	world: {
		terminal: (reference: string) -> (),
		-- A placed thing whose use by hand is heard as `use(p, what: Used)`: its Editor ID, or
		-- "Plugin.esm:123456" for one that has none. It does what it does all the same.
		use: (reference: string) -> (),
		-- Whether the server's data have an item of this Editor ID; nil: not known yet. One made
		-- in the editor is there from the server's next start on.
		has_item: (edid: string) -> boolean?,
		spawn: (form: string, count: number?, at: Place, tag: string?) -> number,
		despawn: (tag: string) -> number,
		alive: (tag: string) -> number?,
		manner: (tag: string, how: Manner) -> number,
		-- The tag's containers are filled by the loot file's preset: again so many minutes
		-- after something was taken out (0: never), and at once when `fresh`.
		stock: (tag: string, preset: string, minutes: number?, fresh: boolean?) -> number,
		-- A cell's Editor ID, or a worldspace's (every cell of it): as authored again, and
		-- what was left lying there (dropped items, bodies, dead players' bags) gone.
		reset_cell: (cell: string) -> number,
		-- A placed reference as it stands now: nil until the server has looked it up (about a
		-- second after the first ask), false for a name that is no placed reference.
		where: (reference: string) -> (Whereabouts | boolean)?,
		-- Straight from one placed reference to another, or to the load door that starts the
		-- way there: nil until looked up, false when no way leads there.
		way: (from: string, to: string) -> (number | boolean)?,
		-- Every placed container whose Editor ID begins so is emptied and given a roll of
		-- the loot file's preset. With a cell (or a worldspace): those in it alone, and ""
		-- is every container there.
		fill: (containers: string, preset: string, cell: string?) -> number,
		lock: (reference: string, level: number?) -> number,
		unlock: (reference: string) -> number,
		respawn: (reference: string) -> number,
		run: (line: string, on: Player?) -> number,
		hour: () -> number,
		days: () -> number,
	},
	chat: {
		broadcast: (text: string, from: string?) -> number,
		notify_all: (text: string) -> number,
		admins: (text: string) -> number,
	},
	events: {
		open: (name: string) -> number,
		close: (name: string) -> number,
		list: () -> { [string]: boolean },
	},
	-- A topic of the server's plugin, by Editor ID. `gate`: the topic is offered to a player
	-- only while the function answers true (asked while the player talks; permission
	-- `quests`). `on`: the function hears the topic chosen.
	dialogue: {
		gate: (topic: string, f: (p: Player, npc: Actor) -> boolean) -> (),
		on: (topic: string, f: (p: Player, npc: Actor) -> ()) -> (),
	},
	store: {
		get: (key: string) -> any,
		set: (key: string, value: any) -> (),
		keys: (prefix: string?) -> { string },
	},
	time: {
		real: () -> number,
		uptime: () -> number,
		frame: () -> number,
		game_hour: () -> number,
		game_days: () -> number,
	},
	quests: {
		rule: (edid: string, rule: QuestRule?) -> (),
		start: (edid: string) -> number,
		stage: (edid: string, stage: number) -> number,
		participant: (edid: string, p: Player) -> number,
	},
}
