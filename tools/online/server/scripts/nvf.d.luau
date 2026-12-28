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
	players: {
		all: () -> { Player },
		count: () -> number,
		max: () -> number,
		get: (name: string) -> Player?,
		by_character: (id: string) -> Player?,
	},
	world: {
		terminal: (reference: string) -> (),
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
