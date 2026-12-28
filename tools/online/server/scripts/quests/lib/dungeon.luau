--!nonstrict
-- Closed dungeons (online-server.md §26.289; the fields: crates/nvf-quests/src/dungeon.rs):
-- a quest that moves its taker, or its party, into a place nobody else may be in, full of
-- enemies and loot, and is done as the last enemy falls. A kind of lib/quest.luau's, which
-- keeps who may take it, its cooldown and the journal; the place itself, who is in it and
-- the way out of it are lib/farm.luau's.
--
--   [dungeon]
--   places = ["cellar", "shop"]   files of places/: one of those free is taken
--   board = true                  listed at the notice board too
--   choose = true                 the taker picks the difficulty (else by its level)
--   limit = 1800                  seconds to clear it in
--   offline = 300                 seconds nobody may be inside before it is lost
--   party = 4                     so many of a party's quest go in at most
--   [[dungeon.tiers]]             difficulties: level, min and max enemies, packs of their
--                                 Editor IDs (one pack a run), caps, xp, loot (a preset)
--
-- It is taken by the offer's topic of its giver, or at the notice board. With a topic
-- `done` it is turned in at the giver once cleared; without one it is paid as it is cleared.
-- The cooldown runs from the taking, so a dungeon lost is waited for like one done, and anew
-- from the reward, as every quest's does; one that
-- failed by the server's fault is forgiven.
--
-- State: `q.<id>` is `taken`; `q.<id>.n` is the reward owed, `{ caps, xp }`, once cleared.
-- One taken, with nothing owed and no run of it, is lost.

local quest = require("lib/quest")
local farm = require("lib/farm")
local terms = require("lib/terms")

local D = {}

local RETRY = 900 -- a dungeon to be done once, lost: seconds until it is tried again [design]

local WORDS = {
	en = {
		tier_title = "How hard?",
		tier_text = "You are taken there at once, your party near you too. Harder: stronger enemies, better loot, more pay.",
		tier_line = "%s: %s enemies, %d caps, %d XP",
		tier_locked = "[level %d] %s",
		need_level = "You need level %d",
		take = "Take",
		close = "Close",
		back = "Back",
		pick = "Pick a line first",
		dead = "Come back to life first",
		in_run = "You are inside a closed place already",
		away = "This place is not on the server now",
		busy = "Others are inside: free in %s at most",
		too_many = "no more than %d go in",
		goal = "Kill everyone inside",
		goal_n = "Kill everyone inside: %d of %d",
		out = "Come out",
		ready = "Turn it in: %s",
		list_title = "Closed dungeons",
		list_text = "Clear a closed place: you are taken there at once.",
		list_free = "%s: %s",
		list_closed = "[not for you yet] %s: %s",
		list_wait = "[again in %s] %s",
		list_done = "[done] %s",
		list_taken = "[taken] %s",
		pay = "%d caps, %d XP",
		pay_from = "from %d caps, %d XP",
	},
	ru = {
		tier_title = "Какая сложность?",
		tier_text = "Тебя сразу перенесёт туда, и группу рядом тоже. Сложнее - сильнее враги, лучше лут, больше награда.",
		tier_line = "%s: врагов %s, %d крышек, %d XP",
		tier_locked = "[уровень %d] %s",
		need_level = "Нужен уровень %d",
		take = "Взять",
		close = "Закрыть",
		back = "Назад",
		pick = "Сначала выбери строку",
		dead = "Сначала вернись к жизни",
		in_run = "Ты уже внутри закрытого места",
		away = "Этого места сейчас нет на сервере",
		busy = "Внутри другие: освободится не позже чем через %s",
		too_many = "внутрь идут не больше %d",
		goal = "Убить всех внутри",
		goal_n = "Убить всех внутри: %d из %d",
		out = "Выйти наружу",
		ready = "Сдать: %s",
		list_title = "Закрытые данжи",
		list_text = "Зачисти закрытое место: тебя сразу перенесёт туда.",
		list_free = "%s: %s",
		list_closed = "[пока недоступно] %s: %s",
		list_wait = "[снова через %s] %s",
		list_done = "[сделано] %s",
		list_taken = "[взято] %s",
		pay = "%d крышек, %d XP",
		pay_from = "от %d крышек, %d XP",
	},
}
local W = WORDS[nvf.config.lang or "en"] or WORDS.en

local function say(key, ...)
	return string.format(W[key] or key, ...)
end

local sites, points = {}, {}
local dungeons, order = {}, {}

-- `list`: the places' files by name; `marks`: the points' files by name.
function D.set(list, marks)
	sites = list
	points = marks
end

-- A spot of a place: a point's name, or `ref:<Editor ID>`, a marker of a plugin's.
local function spot(name)
	if (name or "") == "" then
		return nil
	end
	local ref = string.match(name, "^ref:(.+)$")
	if ref ~= nil then
		return ref
	end
	local at = points[name]
	return if at == nil then nil else { cell = at.cell, x = at.x, y = at.y, z = at.z, yaw = at.yaw }
end

-- Whether a spot is there: a point always, a marker when a plugin of the server has it (one
-- not looked up yet counts as there).
local function there(at)
	return type(at) == "table" or nvf.world.where(at) ~= false
end

local FARM = "@"

-- The place `id` for lib/farm.luau, once, whichever dungeons are in it.
local placed = {}
local function place(id)
	if placed[id] then
		return
	end
	local s = sites[id]
	assert(s ~= nil, "there is no place " .. tostring(id))
	assert(type(s.cell) == "string" and s.cell ~= "", "the place " .. id .. " names its cell")
	local enter = spot(s.enter)
	assert(enter ~= nil, "the place " .. id .. " has an entrance")
	local spawns = {}
	for _, name in s.spawns or {} do
		local at = spot(name)
		if at ~= nil then
			table.insert(spawns, at)
		end
	end
	assert(#spawns > 0, "the place " .. id .. " has a spot for its enemies")
	local leave = spot(s.leave)
	if leave == nil and #(s.doors or {}) == 0 then
		leave = enter
	end
	farm.define({
		id = FARM .. id,
		site = true,
		words = "dungeon",
		name = s.name or id,
		-- An interior, or a worldspace: a player in it is said to be in either by its name.
		world = s.cell,
		enter = enter,
		exit = spot(s.exit),
		leave = leave,
		spawns = spawns,
		doors = s.doors,
		loot = if (s.loot or "") == "" then nil else s.loot,
		chests = true,
		rest = s.rest,
		cooldown = 0,
		guard = function(_p)
			return true
		end,
		on_clear = D.cleared,
		on_void = D.void,
	})
	placed[id] = enter
end

-- The run of this dungeon the player is in, or nil.
local function run_in(p, def)
	local run = farm.run(p)
	return if run ~= nil and run.by == def.id then run else nil
end

local function owed(p, def)
	local v = p:vars()[quest.count_key(def.id)]
	return if type(v) == "table" then v else nil
end

-- What a run pays one of its takers: the difficulty's caps and XP, the dungeon's things and perks.
local function pay(p, def)
	local due = owed(p, def) or {}
	return { caps = due.caps, xp = due.xp, items = def.dungeon.items, perks = def.dungeon.perks }
end

-- One of its takers has cleared it: paid now, or owed at its giver.
function D.cleared(p, run)
	local def = dungeons[run.by]
	if def == nil then
		-- Taken off the server while they were inside: what was promised is paid.
		p:reward(run.tier.xp, run.tier.caps)
		for _, it in run.items or {} do
			p:give(it[1] or it.item, it[2] or it.count or 1, "dungeon " .. tostring(run.by))
		end
		for _, perk in run.perks or {} do
			p:perk(perk)
		end
		return
	end
	local v = p:vars()
	if v[quest.stage_key(def.id)] ~= "taken" or owed(p, def) ~= nil then
		return
	end
	v[quest.count_key(def.id)] = { caps = run.tier.caps, xp = run.tier.xp }
	if def.done then
		p:notify(quest.ready_words(def))
	else
		quest.complete(p, def, pay(p, def))
	end
end

-- It was called off by no fault of theirs: nothing is waited for.
D.on_free = {}
function D.void(p, run)
	local def = dungeons[run.by]
	if def ~= nil then
		quest.drop(p, def.id, "failed")
		terms.forget(p, quest.stage_key(def.id))
	end
	if run.board then
		for _, f in D.on_free do
			f(p)
		end
	end
end

-- The difficulty for a level: the last whose level is not above it.
local function tier_of(def, level)
	local best = def.dungeon.tiers[1]
	for _, t in def.dungeon.tiers do
		if t.level <= level then
			best = t
		end
	end
	return best
end

local K = { alone = true }
quest.kinds.dungeon = K

function K.define(def)
	local d = def.dungeon
	assert(type(d) == "table", "quest.define: " .. def.id .. " has its [dungeon]")
	assert(type(d.places) == "table" and #d.places > 0, "quest.define: " .. def.id .. " names its places")
	assert(type(d.tiers) == "table" and #d.tiers > 0, "quest.define: " .. def.id .. " has a difficulty")
	d.items, d.perks = def.items, def.perks
	d.party = math.max(1, d.party or 4)
	for _, t in d.tiers do
		t.level = t.level or 1
		local packs = {}
		for _, pack in t.packs or {} do
			if #pack > 0 then
				table.insert(packs, pack)
			end
		end
		assert(#packs > 0, "quest.define: " .. def.id .. ": a difficulty names its enemies")
		t.packs = packs
		local low = math.clamp(t.min or 6, 1, 50)
		t.animals = { min = low, max = math.clamp(t.max or low, low, 50) }
		t.caps, t.xp = t.caps or 0, t.xp or 0
		if t.loot == "" then
			t.loot = nil
		end
	end
	table.sort(d.tiers, function(a, b)
		return a.level < b.level
	end)
	-- A place that is not right is left out; with none left there is no dungeon.
	local good = {}
	for _, id in d.places do
		local ok, why = pcall(place, id)
		if ok then
			table.insert(good, id)
		else
			nvf.warn("the dungeon " .. def.id .. ": " .. tostring(why))
		end
	end
	assert(#good > 0, "quest.define: " .. def.id .. " has no place that can be used")
	d.places = good
	def.reward = function(p)
		return pay(p, def)
	end
	dungeons[def.id] = def
	table.insert(order, def.id)
end

function K.able(p, _def)
	if p.dead then
		return false, W.dead
	elseif farm.running(p) ~= nil then
		return false, W.in_run
	end
	return true
end

-- A place of its that is free now, drawn; or nil and why none is.
local function free_place(def)
	local free, soonest, any = {}, nil, false
	for _, id in def.dungeon.places do
		if there(placed[id]) then
			any = true
			local state, x = farm.state(FARM .. id)
			if state == "free" then
				table.insert(free, id)
			else
				local left = if state == "rest" then x else math.max(1, x.deadline - nvf.time.real())
				soonest = math.min(soonest or left, left)
			end
		end
	end
	if #free > 0 then
		return free[math.random(1, #free)]
	end
	return nil, if any then say("busy", terms.time_words(soonest)) else W.away
end

-- `opts`: `tier`, the number of the difficulty picked; `board`, taken at the notice board;
-- `took(list)`, called with those who went in.
function K.take(p, def, list, opts)
	local d = def.dungeon
	local group = {}
	for i, m in list do
		if i <= d.party then
			table.insert(group, m)
		else
			p:tell(quest.say("left_behind", m.name, say("too_many", d.party)))
			m:notify(quest.say("cannot", def.name, say("too_many", d.party)))
		end
	end
	local level = 1
	for _, m in group do
		level = math.max(level, m.level)
	end
	local tier = d.tiers[opts.tier or 0]
	if tier == nil then
		tier = tier_of(def, level)
	elseif p.level < tier.level then
		return nil, say("need_level", tier.level)
	end
	local id, why = free_place(def)
	if id == nil then
		return nil, why
	end
	local ok, no = farm.take(p, FARM .. id, {
		group = group,
		preset = tier.loot,
		rule = { by = def.id, name = def.name, tier = tier, limit = d.limit, offline = d.offline, items = d.items, perks = d.perks, board = opts.board },
	})
	if not ok then
		return nil, no
	end
	if opts.took ~= nil then
		opts.took(group)
	end
	return group
end

-- The wait of each who took it begins now.
function K.begin(p, def)
	local secs = if (def.cooldown or 0) > 0 then def.cooldown else RETRY
	p:timer(quest.stage_key(def.id), secs)
end

-- Given up: out of it, if it is still inside.
function K.left(p, def)
	if run_in(p, def) ~= nil then
		farm.leave(p)
	end
end

function K.met(p, def)
	return owed(p, def) ~= nil
end

function K.progress(p, def)
	local run = run_in(p, def)
	if owed(p, def) ~= nil or run == nil then
		return if run == nil and owed(p, def) == nil then 0 else 1, 1
	end
	local all = math.max(run.animals or 1, 1)
	return math.clamp(all - farm.alive(run), 0, all), all
end

function K.words(p, def)
	local have, of = K.progress(p, def)
	return if of == 1 then W.goal else say("goal_n", have, of)
end

function K.objectives(p, def)
	return { { text = K.words(p, def), done = owed(p, def) ~= nil } }
end

-- Taken with the difficulty to be picked, where it is the taker's to pick.
local function refused(p, ok, why)
	if not ok and why ~= nil then
		p:notify(why)
	end
	return not ok
end

-- "3", or "3-5".
local function count_words(n)
	return if n.min == n.max then tostring(n.min) else string.format("%d-%d", n.min, n.max)
end

local function tiers_window(p, def, opts, back)
	local list = {}
	for _, t in def.dungeon.tiers do
		local name = t.name or tostring(t.level)
		table.insert(list, if p.level < t.level then say("tier_locked", t.level, name) else say("tier_line", name, count_words(t.animals), t.caps, t.xp))
	end
	p:window({
		id = "dungeon_tier",
		title = def.name,
		text = W.tier_text,
		list = list,
		buttons = { { id = "take", label = W.take }, if back then { id = "back", label = W.back } else { id = "close", label = W.close } },
		on = function(q, button, selected, _input)
			if button == "back" and back then
				back(q)
			elseif button == "take" then
				if selected == nil or def.dungeon.tiers[selected] == nil then
					q:notify(W.pick)
					tiers_window(q, def, opts, back)
					return
				end
				local with = table.clone(opts)
				with.tier = selected
				if refused(q, quest.start(q, def.id, with)) then
					tiers_window(q, def, opts, back)
				end
			end
		end,
	})
end

-- The dungeon is asked for: taken, or its difficulties shown. `back(p)`: the window before.
function D.ask(p, def, opts, back)
	opts = opts or {}
	local ok, why = quest.can_take(p, def.id)
	if ok and opts.also ~= nil then
		ok, why = opts.also(p)
	end
	if ok then
		-- No difficulty is asked for while there is nowhere to go.
		local id
		id, why = free_place(def)
		ok = id ~= nil
	end
	if refused(p, ok, why) then
		return false
	end
	if def.dungeon.choose and #def.dungeon.tiers > 1 then
		tiers_window(p, def, opts, back)
		return true
	end
	return not refused(p, quest.start(p, def.id, opts))
end

function K.ask(p, def)
	D.ask(p, def)
end

-- The notice board's part: the dungeons listed there, or whether there are any.

function D.listed()
	local out = {}
	for _, id in order do
		if dungeons[id].dungeon.board and quest.exists(id) then
			table.insert(out, dungeons[id])
		end
	end
	return out
end

local function line(p, def)
	local state, a = quest.state(p, def.id)
	if state == "taken" or state == "ready" then
		return say("list_taken", def.name)
	elseif state == "done" then
		return say("list_done", def.name)
	elseif state == "wait" then
		return say("list_wait", terms.time_words(a), def.name)
	end
	local ok, why = quest.can_take(p, def.id)
	if ok then
		local id
		id, why = free_place(def)
		ok = id ~= nil
	end
	if not ok then
		return say("list_closed", def.name, why)
	end
	local t = if def.dungeon.choose then def.dungeon.tiers[1] else tier_of(def, p.level)
	return say("list_free", def.name, say(if def.dungeon.choose and #def.dungeon.tiers > 1 then "pay_from" else "pay", t.caps, t.xp))
end

-- The dungeons as a window; `opts` go with a taking (`K.take`), `back(p)` is the board.
function D.window(p, opts, back)
	local defs = D.listed()
	local list = {}
	for _, def in defs do
		table.insert(list, line(p, def))
	end
	local again = function(q)
		D.window(q, opts, back)
	end
	p:window({
		id = "dungeons",
		title = W.list_title,
		text = W.list_text,
		list = list,
		buttons = { { id = "take", label = W.take }, { id = "back", label = W.back } },
		on = function(q, button, selected, _input)
			if button == "back" then
				back(q)
			elseif button == "take" then
				local def = selected and defs[selected]
				if def == nil then
					q:notify(W.pick)
					again(q)
				elseif not D.ask(q, def, opts, again) then
					again(q)
				end
			end
		end,
	})
end

D.title = W.list_title

-- What became of those who took one: paid when it was cleared while they were away, lost
-- when they are in no run of it any more.
local function look()
	for _, id in order do
		for _, name in dungeons[id].dungeon.places do
			there(placed[name])
		end
	end
	for _, p in nvf.players.all() do
		if p.ready and p.character_id ~= nil then
			local v = p:vars()
			for _, id in order do
				local def = dungeons[id]
				if v[quest.stage_key(id)] == "taken" and owed(p, def) == nil then
					local run = run_in(p, def)
					if run == nil then
						quest.drop(p, id, "failed")
						nvf.log(p.name .. " lost the dungeon " .. id)
					elseif run.cleared then
						D.cleared(p, run)
					end
				end
			end
		end
	end
end

function D.run()
	if #order > 0 then
		nvf.every(2, look)
	end
end

return D
