--!nonstrict
-- A "farm": a closed place one player or one party clears of animals for a reward, and
-- nobody else can take while they are at it (tools/online/server/scripts/README.md,
-- online-server.md §26.205). It is one cell of the server's plugin, not a copy of one:
-- the server has no instances yet, so the farm is busy for everyone else until it is done
-- and has rested.
--
--   local farm = require("lib/farm")
--   farm.define({
--     id = "goodsprings", name = "The farm by Goodsprings",
--     cell = "MPFarm01",             -- the closed cell, by Editor ID; or, for a farm
--                                    -- under the sky, world = "MPFarm02": a worldspace
--                                    -- of the plugin, all of it closed
--     enter = "MPFarm01Enter",       -- where the takers are put (a marker in the cell)
--     exit = "MPFarm01Exit",         -- where they come out (a marker by the giver)
--     spawns = { "MPFarm01Spawn1", "MPFarm01Spawn2" },  -- markers the animals appear at
--     board = "MPFarmBoardGoodsprings",  -- a terminal that lists the farm (optional)
--     offer = "MPFarm01Offer", done = "MPFarm01Done",  -- the giver's topics (optional)
--     animals = { min = 9, max = 12 },
--     tiers = {                      -- by the highest level among the takers
--       { level = 1, forms = { "NVCrGecko", "CrCoyote" }, caps = 100, xp = 150 },
--       { level = 8, forms = { "NVCrGoldenGecko", "NVCrNightStalker" }, caps = 250, xp = 400 },
--     },
--     limit = 1800, rest = 300, cooldown = 3600, party = 4, offline = 300,
--   })
--
-- How it goes: taken (at the board, by the topic `offer`, or by an admin's `/farm take`),
-- the taker and its party's members standing in the same cell are moved to `enter`, and 9
-- to 12 animals of the tier are spawned at the markers. Anyone else who comes into the
-- cell is put out at `exit`. When no animal lives the farm is cleared: each taker is owed
-- the tier's caps and XP, paid at the board or by the topic `done`. They may stay to loot
-- until the time limit; when they have all left (`/farm leave` moves one out), or at the
-- limit, the animals' bodies go, the cell's containers and items are reset and the farm
-- rests. It fails, with nothing owed, when the limit comes before it is cleared, when
-- every taker has died, or when none of them has been inside for `offline` seconds.
--
-- Another module can run a closed place of its own on this (board.luau's warehouses):
--   `hidden = true`     it is in no list of farms;
--   `words = "ware"`    its words are the `ware_...` ones where there are any;
--   `guard = f(p)`      asked in place of the farm's own cooldown and owed reward;
--   `on_take = f(p)`    called for each taker as it is taken;
--   `on_void = f(p)`    called for each when the run was called off for want of anyone inside;
--   `pay_now = true`    the reward is paid as it is cleared, not at a board;
--   `loot = "MPWare01Loot"`  its containers (the beginning of their Editor IDs), filled as it
--                       is taken from the loot preset `M.take`'s `opts.preset` names;
--   `doors = { "MPWare01Exit01" }`  terminals inside (shaped as doors) whose use takes the
--                       player out; asked first while the place is not cleared;
--   `exit` left out     each taker comes out where it stood when it took the place.
-- `M.take(p, id, { tier = 2, preset = "..." })` takes it at a tier of the taker's choice.
--
-- A place of the editor's (dungeon.luau, online-server.md §26.289) says only where it is
-- (`site = true`: no tiers, no pay); what goes on in it comes with each taking, `opts.rule`:
-- `{ by, name, tier, limit, offline, items, perks, board }`, and `opts.group`, who goes in. Its
-- `enter`, `spawns` and `exit` may be spots as well as markers, and:
--   `leave = spot`      inside: who comes back to it is asked whether to leave;
--   `chests = true`     every container of the cell is filled (or those `loot` names);
--   `on_clear = f(p, run)`  called for each taker as the place is cleared;
--   `on_void = f(p, run)`   as above.
--
-- A run is kept whole in the package's store as it changes, so a reload of the package (each
-- Publish of the editor's) goes on with it, by the tier and the time it began with. A
-- restart of the server ends it: its creatures are of the start before.

local M = {}

local farms = {}
-- The doors that lead out of a place, by their Editor ID in small letters.
local doors = {}
local order = {}
-- The runs under way, by farm: tag, members (character ids), names, out (those who died
-- or left by command), tier, started, deadline, cleared, seen, away.
local runs = {}

local WORDS = {
	en = {
		title = "Farms",
		board_text = "A farm is cleared by one player or one party at a time. Reward for your level: %s.",
		row_free = "%s: free (%d caps, %d XP)",
		row_busy = "%s: taken by %s, %s left",
		row_rest = "%s: resting, free in %s",
		row_wait = "%s: you can go again in %s",
		take = "Take",
		collect = "Reward",
		close = "Close",
		pick = "Pick a line first",
		unknown = "No such farm",
		busy = "This farm is taken by %s",
		rest = "This farm is resting: free in %s",
		cooldown = "You can take a farm again in %s",
		dead = "Come back to life first",
		in_run = "You are clearing a farm already",
		owed = "Take your reward for the last farm first",
		left_behind = "%s stays behind: %s",
		taken = "%s: clear it of %d animals in %s. /farm leave takes you out.",
		closed = "This place is closed: someone else is clearing it",
		cleared = "%s is cleared. Loot what you like, then go back for your reward (%d caps, %d XP).",
		failed_time = "%s: time is up, the farm is lost",
		failed_dead = "%s: everyone fell, the farm is lost",
		failed_away = "%s: nobody was there, the farm is lost",
		failed_admin = "%s: called off",
		failed_spawn = "%s: no animals came, called off",
		over = "%s: time is up, you are out",
		fell = "You fell: you are out of %s",
		out = "You left %s",
		not_inside = "You are in no farm",
		nothing_owed = "Nobody owes you a farm's reward",
		paid = "Reward for %s: %d caps, %d XP",
		ware_closed = "This warehouse is closed: someone else is clearing it",
		ware_taken = "%s: kill all %d inside, you have %s. The door (or /farm leave) takes you out.",
		ware_cleared = "%s is cleared: %d caps, %d XP. Take the loot and leave by the door.",
		ware_failed_time = "%s: time is up, the job is lost",
		ware_failed_dead = "%s: everyone fell, the job is lost",
		ware_failed_away = "%s: nobody was there, the job is lost",
		ware_failed_spawn = "%s: nobody was inside, called off",
		ware_in_run = "You are clearing a place already",
		ware_pip_clear = "Kill everyone in the warehouse (%d)",
		ware_pip_back = "Take the loot and leave by the door",
		door_title = "Leave?",
		door_text = "It is not cleared yet. If you leave now, the job is lost to you.",
		door_text_clear = "It is cleared. Leave now?",
		door_go = "Leave",
		door_stay = "Stay",
		dungeon_busy = "Others are inside: %s",
		dungeon_rest = "It is being made ready: free in %s",
		dungeon_closed = "This place is closed: others are inside",
		dungeon_taken = "%s: kill all %d inside, you have %s. /farm leave takes you out.",
		dungeon_cleared = "%s is cleared. Take the loot and leave.",
		dungeon_failed_time = "%s: time is up",
		dungeon_failed_dead = "%s: everyone fell or left",
		dungeon_failed_away = "%s: nobody was inside for too long",
		dungeon_failed_gone = "%s: this place was taken off the server",
		dungeon_failed_spawn = "%s: nobody was inside, called off",
		dungeon_in_run = "You are inside another closed place already",
		help = "farm (the farms) | leave (admins: take <id> | reset <id>)",
		reset = "%s: reset",
		pip_clear = "Clear the farm of its animals (%d)",
		pip_cleared = "Clear the farm of its animals",
		pip_back = "Go back for your reward (%d caps, %d XP)",
	},
	ru = {
		title = "Фермы",
		board_text = "Ферму зачищает один игрок или одна группа. Награда для твоего уровня: %s.",
		row_free = "%s: свободна (%d крышек, %d XP)",
		row_busy = "%s: занята (%s), осталось %s",
		row_rest = "%s: отдыхает, свободна через %s",
		row_wait = "%s: тебе снова можно через %s",
		take = "Взять",
		collect = "Награда",
		close = "Закрыть",
		pick = "Сначала выбери строку",
		unknown = "Такой фермы нет",
		busy = "Эту ферму сейчас зачищает %s",
		rest = "Эта ферма отдыхает: свободна через %s",
		cooldown = "Ты сможешь взять ферму снова через %s",
		dead = "Сначала вернись к жизни",
		in_run = "Ты уже зачищаешь ферму",
		owed = "Сначала забери награду за прошлую ферму",
		left_behind = "%s остаётся: %s",
		taken = "%s: убей %d животных за %s. /farm leave выводит наружу.",
		closed = "Это место закрыто: его сейчас зачищают другие",
		cleared = "%s зачищена. Собери добычу и возвращайся за наградой (%d крышек, %d XP).",
		failed_time = "%s: время вышло, ферма провалена",
		failed_dead = "%s: все погибли, ферма провалена",
		failed_away = "%s: внутри никого не было, ферма провалена",
		failed_admin = "%s: отменена",
		failed_spawn = "%s: животные не появились, отменена",
		over = "%s: время вышло, ты снаружи",
		fell = "Ты погиб: ферма %s для тебя закончена",
		out = "Ты вышел: %s",
		not_inside = "Ты не на ферме",
		nothing_owed = "Награды за ферму для тебя нет",
		paid = "Награда за %s: %d крышек, %d XP",
		ware_closed = "Этот склад закрыт: его сейчас зачищают другие",
		ware_taken = "%s: убей всех внутри (%d), времени %s. Выход через дверь (или /farm leave).",
		ware_cleared = "%s: зачищено, %d крышек, %d XP. Забирай лут и выходи через дверь.",
		ware_failed_time = "%s: время вышло, задание провалено",
		ware_failed_dead = "%s: все погибли, задание провалено",
		ware_failed_away = "%s: внутри никого не было, задание провалено",
		ware_failed_spawn = "%s: внутри никого не оказалось, отменено",
		ware_in_run = "Ты уже зачищаешь другое место",
		ware_pip_clear = "Убить всех на складе (%d)",
		ware_pip_back = "Забрать лут и выйти через дверь",
		door_title = "Выйти?",
		door_text = "Ещё не зачищено. Если выйдешь сейчас, задание для тебя провалено.",
		door_text_clear = "Здесь зачищено. Выйти?",
		door_go = "Выйти",
		door_stay = "Остаться",
		dungeon_busy = "Внутри другие: %s",
		dungeon_rest = "Место готовят заново: свободно через %s",
		dungeon_closed = "Это место закрыто: внутри другие",
		dungeon_taken = "%s: убей всех внутри (%d), времени %s. /farm leave выводит наружу.",
		dungeon_cleared = "%s: зачищено. Забирай лут и выходи.",
		dungeon_failed_time = "%s: время вышло",
		dungeon_failed_dead = "%s: все погибли или вышли",
		dungeon_failed_away = "%s: внутри слишком долго никого не было",
		dungeon_failed_gone = "%s: это место убрали с сервера",
		dungeon_failed_spawn = "%s: внутри никого не оказалось, отменено",
		dungeon_in_run = "Ты уже внутри другого закрытого места",
		help = "farm (фермы) | leave (админы: take <id> | reset <id>)",
		reset = "%s: сброшена",
		pip_clear = "Зачистить ферму от животных (%d)",
		pip_cleared = "Зачистить ферму от животных",
		pip_back = "Вернуться за наградой (%d крышек, %d XP)",
	},
}
local W = WORDS[nvf.config.lang or "en"] or WORDS.en

local function say(key, ...)
	return string.format(W[key] or key, ...)
end

-- The words of a place: its own kind's where there are any (`words`).
local function say_of(def, key, ...)
	local own = if def.words then def.words .. "_" .. key else key
	return say(if W[own] then own else key, ...)
end

local function time_words(secs)
	if secs < 60 then
		return string.format("%d s", math.max(1, math.ceil(secs)))
	end
	local m = math.ceil(secs / 60)
	if m < 60 then
		return string.format("%d min", m)
	end
	return string.format("%d h %d min", math.floor(m / 60), m % 60)
end

local CD = "farm.cd"

local function rest_name(id)
	return "farm.rest:" .. id
end

local function run_key(id)
	return "farm.run:" .. id
end

-- When the server started: a run of another start is over.
local function started_at()
	return nvf.time.real() - nvf.time.uptime()
end

-- Keep a run as it is now.
local function save(id)
	nvf.store.set(run_key(id), runs[id])
end

-- What a run is called: a place of the editor's has as many names as dungeons are in it.
local function name_of(def, run)
	return run.name or def.name
end

-- The tier for a level: the last whose level is not above it.
local function tier_of(def, level)
	local best = def.tiers[1]
	for _, t in def.tiers do
		if t.level <= level then
			best = t
		end
	end
	return best
end

-- The run a character is a taker of (and still in), if any.
local function run_of(character)
	for id, run in runs do
		for _, ch in run.members do
			if ch == character and not run.out[ch] then
				return id, run
			end
		end
	end
	return nil
end

-- Whether a place a player is said to be in (`p.cell`, a `cell_enter`'s cell) is the
-- farm: its cell, or any cell of its worldspace (a named one, or "<worldspace> x,y").
local function at(def, cell)
	local c = string.lower(cell)
	if def.cell_lower ~= nil then
		return c == def.cell_lower
	end
	if c == def.world_lower or string.sub(c, 1, #def.world_lower + 1) == def.world_lower .. " " then
		return true
	end
	return def.cells_lower[c] == true
end

local function inside(def, p)
	return p ~= nil and p.valid and p.ready and at(def, p.cell or "")
end

-- Put a player out: at the place's exit, or where it stood when it took the place.
local BACK = "farm_back"
local function put_out(def, p)
	if def.exit ~= nil then
		p:teleport(def.exit)
		return
	end
	local back = p:vars()[BACK]
	if type(back) == "table" and type(back.cell) == "string" then
		p:teleport({ cell = back.cell, x = back.x, y = back.y, z = back.z })
	elseif def.board_place ~= nil then
		p:teleport(def.board_place)
	else
		nvf.warn("farm " .. def.id .. ": nowhere to put " .. p.name .. " out")
	end
end

-- Where a player stands, as a place to come back to: its cell, or its worldspace.
local function remember(p)
	local pos = p.pos
	if pos ~= nil and (p.cell or "") ~= "" then
		p:vars()[BACK] = { cell = (string.gsub(p.cell, " %-?%d+,%-?%d+$", "")), x = pos.x, y = pos.y, z = pos.z }
	end
end

-- Whether two of them are one cell: the ranch of a file, say, and a place of the editor's.
local function same_cell(a, b)
	return string.lower(a.cell or a.world) == string.lower(b.cell or b.world)
end

-- The run's takers who play now: each as a player.
local function members(run)
	local out = {}
	for _, ch in run.members do
		local p = nvf.players.by_character(ch)
		if p ~= nil and p.valid then
			table.insert(out, p)
		end
	end
	return out
end

-- `free`, `busy` or `rest`; then the run, or the seconds of rest left.
function M.state(id)
	if runs[id] ~= nil then
		return "busy", runs[id]
	end
	for other, run in runs do
		if farms[id] ~= nil and same_cell(farms[other], farms[id]) then
			return "busy", run
		end
	end
	local left = nvf.timer_left(rest_name(id))
	if left ~= nil then
		return "rest", left
	end
	return "free"
end

-- The end of a run: the takers still inside are put out, the animals and their bodies go,
-- the cell is as authored again, and the farm rests.
local function close(id, why)
	local def, run = farms[id], runs[id]
	if run == nil then
		return
	end
	runs[id] = nil
	for _, p in members(run) do
		if why ~= nil and not run.out[p.character_id] then
			p:notify(say_of(def, why, name_of(def, run)))
			if why == "failed_spawn" and def.on_void ~= nil then
				def.on_void(p, run)
			end
		end
		if inside(def, p) then
			put_out(def, p)
		end
	end
	nvf.world.despawn(run.tag)
	nvf.world.reset_cell(def.cell or def.world)
	nvf.store.set(run_key(id), nil)
	if def.rest > 0 then
		nvf.timer(rest_name(id), def.rest)
	end
	nvf.log("farm " .. id .. " closed" .. (if why then " (" .. why .. ")" else ""))
end

-- Whether the player may take the farm now: true, or false and why. Reads only.
function M.can_take(p, id)
	local def = farms[id]
	if def == nil then
		return false, W.unknown
	end
	local state, x = M.state(id)
	if state == "busy" then
		return false, say_of(def, "busy", table.concat(x.names, ", "))
	elseif state == "rest" then
		return false, say_of(def, "rest", time_words(x))
	end
	if p.dead then
		return false, W.dead
	end
	if run_of(p.character_id) ~= nil then
		return false, say_of(def, "in_run")
	end
	if def.guard ~= nil then
		return def.guard(p)
	end
	if p:vars().farm_due ~= nil then
		return false, W.owed
	end
	local left = p:timer_left(CD)
	if left ~= nil then
		return false, say("cooldown", time_words(left))
	end
	return true
end

function M.take(p, id, opts)
	opts = opts or {}
	local ok, why = M.can_take(p, id)
	if not ok then
		return false, why
	end
	local def = farms[id]
	-- The taker and its party's members beside it (in its cell), as many as the farm takes.
	local group = opts.group or { p }
	if opts.group == nil and p.party ~= nil then
		for _, m in p:party_members() do
			if #group >= def.party then
				break
			end
			if m.character_id ~= p.character_id and m.ready and m.cell == p.cell then
				local can, no = M.can_take(m, id)
				if can then
					table.insert(group, m)
				else
					p:tell(say("left_behind", m.name, no))
				end
			end
		end
	end
	local level = 1
	local run = { members = {}, names = {}, out = {} }
	for _, m in group do
		level = math.max(level, m.level)
		table.insert(run.members, m.character_id)
		table.insert(run.names, m.name)
	end
	local now = nvf.time.real()
	local rule = opts.rule or {}
	local tier = rule.tier or def.tiers[opts.tier or 0] or tier_of(def, level)
	local limit = rule.limit or def.limit
	local many = tier.animals or def.animals
	local n = math.random(many.min, many.max)
	run.tag = "farm:" .. id .. ":" .. math.floor(now)
	run.cell = def.cell or def.world
	run.exit = def.exit
	run.boot = started_at()
	run.by, run.name, run.items, run.perks, run.board = rule.by, rule.name, rule.items, rule.perks, rule.board
	run.offline = rule.offline
	run.tier = { level = tier.level, caps = tier.caps or 0, xp = tier.xp or 0 }
	run.animals = n
	run.started = now
	run.deadline = now + limit
	-- One pack a run: kinds that are enemies would kill each other before the taker comes.
	-- What the last ones left lying is not this run's (a restart, an admin's visit).
	nvf.world.reset_cell(def.cell or def.world)
	local pack = if tier.packs then tier.packs[math.random(1, #tier.packs)] else tier.forms
	for i = 1, n do
		local form = pack[math.random(1, #pack)]
		nvf.world.spawn(form, 1, def.spawns[(i - 1) % #def.spawns + 1], run.tag)
	end
	runs[id] = run
	save(id)
	if opts.preset ~= nil then
		if def.chests then
			nvf.world.fill(def.loot or "", opts.preset, def.cell or def.world)
		elseif def.loot ~= nil then
			nvf.world.fill(def.loot, opts.preset)
		end
	end
	for _, m in group do
		if def.exit == nil then
			remember(m)
		end
		if def.on_take ~= nil then
			def.on_take(m)
		end
		m:teleport(def.enter)
		m:notify(say_of(def, "taken", name_of(def, run), n, time_words(limit)))
	end
	nvf.log("farm " .. id .. " taken by " .. table.concat(run.names, ", ") .. ": " .. n .. " animals of the level " .. tier.level .. " tier")
	return true
end

-- Pay what the player is owed for a cleared farm: true, or false and why.
function M.collect(p)
	local v = p:vars()
	local due = v.farm_due
	if due == nil then
		return false, W.nothing_owed
	end
	p:exchange({ why = "farm " .. tostring(due.id), caps = due.caps, xp = due.xp, clear = { "farm_due" } }, function(ok, _why)
		if ok then
			p:notify(say("paid", due.name or "", due.caps or 0, due.xp or 0))
			nvf.log(p.name .. " was paid for the farm " .. tostring(due.id))
		end
	end)
	return true
end

-- One taker out of its farm by its own word.
function M.leave(p)
	local id, run = run_of(p.character_id)
	if id == nil then
		return false, W.not_inside
	end
	local def = farms[id]
	run.out[p.character_id] = true
	save(id)
	if inside(def, p) then
		put_out(def, p)
	end
	p:notify(say("out", name_of(def, run)))
	return true
end

-- A door of the place used from inside: out, asked first where that loses the job (`ask`:
-- in any case, for who only walked up to a way out).
function M.door(p, id, ask)
	local def, run = farms[id], runs[id]
	if not inside(def, p) then
		return
	end
	local mine = run_of(p.character_id)
	if mine ~= id then
		-- No taker of this run (an admin looking round, one the run has left behind).
		put_out(def, p)
	elseif run.cleared and not ask then
		M.leave(p)
	else
		p:window({
			id = "farm_door",
			title = W.door_title,
			text = if run.cleared then W.door_text_clear else W.door_text,
			list = {},
			buttons = { { id = "leave", label = W.door_go }, { id = "stay", label = W.door_stay } },
			on = function(q, button, _selected, _input)
				if button == "leave" and run_of(q.character_id) == id then
					M.leave(q)
				end
			end,
		})
	end
end

local function everyone_out(run)
	for _, ch in run.members do
		if not run.out[ch] then
			return false
		end
	end
	return true
end

local function clear(id)
	local def, run = farms[id], runs[id]
	run.cleared = true
	for _, ch in run.members do
		local p = nvf.players.by_character(ch)
		if p ~= nil and p.valid and not run.out[ch] then
			-- The wait is for a farm cleared: one lost costs only the farm's own rest.
			if def.cooldown > 0 then
				p:timer(CD, def.cooldown)
			end
			if def.pay_now then
				p:reward(run.tier.xp, run.tier.caps)
			elseif not def.site then
				p:vars().farm_due = { id = id, name = def.name, caps = run.tier.caps, xp = run.tier.xp }
			end
			p:notify(say_of(def, "cleared", name_of(def, run), run.tier.caps, run.tier.xp))
			if def.on_clear ~= nil then
				def.on_clear(p, run)
			end
		end
	end
	save(id)
	nvf.log("farm " .. id .. " cleared by " .. table.concat(run.names, ", "))
end

-- A way out that is only a spot: who has gone from it and comes back is asked once.
local WAY_NEAR = 160
local WAY_FAR = 500
local gone_from = {}
local function way_out(def, run, p)
	local d = p:distance(def.leave)
	local ch = p.character_id
	if d == nil then
		return
	elseif d >= WAY_FAR then
		gone_from[ch] = run.tag
	elseif d <= WAY_NEAR and gone_from[ch] == run.tag then
		gone_from[ch] = nil
		M.door(p, def.id, true)
	end
end

local function look()
	local now = nvf.time.real()
	for _, id in order do
		local def, run = farms[id], runs[id]
		if run ~= nil then
			if not run.cleared then
				local alive = nvf.world.alive(run.tag)
				if alive ~= nil and alive > 0 then
					if not run.seen then
						run.seen = true
						save(id)
					end
				elseif alive == 0 and run.seen then
					clear(id)
				elseif not run.seen and now - run.started > 20 then
					-- Nothing ever lived under the tag: the forms or the markers are wrong.
					nvf.warn("farm " .. id .. ": none of its animals appeared (its forms and spawn markers?)")
					close(id, "failed_spawn")
				end
			end
		end
		run = runs[id]
		if run ~= nil then
			local here = 0
			for _, p in members(run) do
				if not run.out[p.character_id] and inside(def, p) then
					here += 1
					if def.leave ~= nil and not p.dead then
						way_out(def, run, p)
					end
				end
			end
			if here > 0 then
				run.away = nil
			else
				run.away = run.away or now
			end
			if now >= run.deadline then
				close(id, if run.cleared then "over" else "failed_time")
			elseif everyone_out(run) then
				close(id, if run.cleared then nil else "failed_dead")
			elseif run.away ~= nil and run.cleared and now - run.away >= 10 then
				close(id, nil)
			elseif run.away ~= nil and not run.cleared and now - run.away >= (run.offline or def.offline) then
				close(id, "failed_away")
			end
		end
	end
end

-- The place a player is clearing now: its id, and whether it is cleared already.
function M.running(p)
	local id, run = run_of(p.character_id)
	if id == nil then
		return nil
	end
	return id, run.cleared == true
end

-- The run a player is in, as it is kept; nil: none.
function M.run(p)
	local _, run = run_of(p.character_id)
	return run
end

-- How many of a run's enemies live, as far as the server has counted them.
function M.alive(run)
	return if run.cleared then 0 else nvf.world.alive(run.tag) or run.animals or 0
end

-- The player's farm in its Pip-Boy's list (`quest.pipboy_part`, §26.218): the run it is in,
-- or the reward it is owed.
function M.pipboy(p)
	local id, run = run_of(p.character_id)
	if id ~= nil and farms[id].site then
		-- The dungeon is a quest of the player's: listed there.
		return {}
	elseif id ~= nil then
		local def = farms[id]
		local objectives = { { text = say_of(def, "pip_clear", run.animals or 0), done = run.cleared == true } }
		if run.cleared then
			table.insert(objectives, { text = say_of(def, "pip_back", run.tier.caps, run.tier.xp), done = false, at = def.board })
		end
		return { { id = "farm:" .. id, name = def.name, state = "running", objectives = objectives } }
	end
	local due = p:vars().farm_due
	if type(due) == "table" and due.id ~= nil then
		return { { id = "farm:" .. tostring(due.id), name = due.name or tostring(due.id), state = "running", objectives = { { text = W.pip_cleared, done = true }, { text = say("pip_back", due.caps or 0, due.xp or 0), done = false, at = (farms[due.id] or {}).board } } } }
	end
	return {}
end

-- The board: the farms it lists, each with its state, and the reward for the reader's level.
function M.board(p, ids)
	local list = {}
	for _, id in ids do
		local def = farms[id]
		local state, x = M.state(id)
		local tier = tier_of(def, p.level)
		if state == "busy" then
			table.insert(list, say("row_busy", def.name, table.concat(x.names, ", "), time_words(math.max(1, x.deadline - nvf.time.real()))))
		elseif state == "rest" then
			table.insert(list, say("row_rest", def.name, time_words(x)))
		elseif p:timer_left(CD) ~= nil then
			table.insert(list, say("row_wait", def.name, time_words(p:timer_left(CD))))
		else
			table.insert(list, say("row_free", def.name, tier.caps or 0, tier.xp or 0))
		end
	end
	local first = farms[ids[1]]
	local mine = first and tier_of(first, p.level)
	p:window({
		id = "farms",
		title = W.title,
		text = say("board_text", if mine then string.format("%d / %d", mine.caps or 0, mine.xp or 0) else "-"),
		list = list,
		buttons = { { id = "take", label = W.take }, { id = "collect", label = W.collect }, { id = "close", label = W.close } },
		on = function(q, button, selected, _input)
			if button == "take" then
				local id = selected and ids[selected]
				if id == nil then
					q:notify(W.pick)
					return
				end
				local ok, why = M.take(q, id)
				if not ok then
					q:notify(why)
				end
			elseif button == "collect" then
				local ok, why = M.collect(q)
				if not ok then
					q:notify(why)
				end
			end
		end,
	})
end

-- End a run that is only a row of the store: its animals go, the cell is as authored again
-- and the place (`def`, nil: none has it any more) rests. Those still inside come out.
local function drop_left(id, left, def)
	nvf.store.set(run_key(id), nil)
	if type(left) ~= "table" or type(left.tag) ~= "string" then
		return
	end
	nvf.world.despawn(left.tag)
	local cell = left.cell or (def and (def.cell or def.world))
	if cell ~= nil then
		local was = { id = id, exit = if def then def.exit else left.exit, world_lower = string.lower(cell), cells_lower = {} }
		for _, p in if left.members then members(left) else {} do
			if inside(was, p) then
				put_out(was, p)
				p:notify(say("dungeon_failed_gone", left.name or id))
			end
		end
		-- Not under the feet of those who clear it now by another name.
		local used = false
		for other, _ in runs do
			used = used or string.lower(farms[other].cell or farms[other].world) == was.world_lower
		end
		if not used then
			nvf.world.reset_cell(cell)
		end
	end
	if def ~= nil and def.rest > 0 then
		nvf.timer(rest_name(id), def.rest)
	end
	nvf.log("farm " .. id .. ": the run a restart cut short is closed")
end

function M.define(def)
	assert(type(def.id) == "string" and #def.id >= 1 and #def.id <= 40, "farm.define: an id of 1 to 40 bytes")
	assert(farms[def.id] == nil, "farm.define: " .. def.id .. " is defined twice")
	assert(type(def.enter) == "table" or (type(def.enter) == "string" and def.enter ~= ""), "farm.define: " .. def.id .. " names its enter")
	if def.site then
		def.hidden, def.tiers = true, {}
	end
	assert(def.hidden or (type(def.exit) == "string" and def.exit ~= ""), "farm.define: " .. def.id .. " names its exit")
	if def.cell == "" then
		def.cell = nil
	end
	if def.world == "" then
		def.world = nil
	end
	assert((type(def.cell) == "string") ~= (type(def.world) == "string"), "farm.define: " .. def.id .. " names its cell or its world, one of them")
	assert(type(def.spawns) == "table" and #def.spawns >= 1, "farm.define: " .. def.id .. " names its spawn markers")
	assert(type(def.tiers) == "table" and (def.site or #def.tiers >= 1), "farm.define: " .. def.id .. " has a tier")
	for _, t in def.tiers do
		assert(type(t.level) == "number", "farm.define: " .. def.id .. ": a tier has its level")
		for _, pack in t.packs or { t.forms or {} } do
			assert(type(pack) == "table" and #pack >= 1, "farm.define: " .. def.id .. ": a tier has its forms, or packs of them")
		end
		assert(t.packs == nil or #t.packs >= 1, "farm.define: " .. def.id .. ": a tier's packs are not empty")
	end
	table.sort(def.tiers, function(a, b)
		return a.level < b.level
	end)
	def.name = def.name or def.id
	def.cell_lower = if def.cell ~= nil then string.lower(def.cell) else nil
	def.world_lower = if def.world ~= nil then string.lower(def.world) else nil
	-- The worldspace's cells that have an Editor ID of their own (`cells`, optional): a
	-- player in one is said to be in it, not in "<worldspace> x,y".
	def.cells_lower = {}
	for _, c in def.cells or {} do
		def.cells_lower[string.lower(c)] = true
	end
	def.animals = def.animals or {}
	def.animals.min = math.clamp(def.animals.min or 9, 1, 50)
	def.animals.max = math.clamp(def.animals.max or 12, def.animals.min, 50)
	-- A tier may say its own number of animals.
	for _, t in def.tiers do
		if t.animals ~= nil then
			local low = math.clamp(t.animals.min or def.animals.min, 1, 50)
			t.animals = { min = low, max = math.clamp(t.animals.max or low, low, 50) }
		end
	end
	def.limit = def.limit or 1800
	def.rest = def.rest or 300
	def.cooldown = def.cooldown or 3600
	def.party = math.max(1, def.party or 4)
	def.offline = def.offline or 300
	farms[def.id] = def
	table.insert(order, def.id)
	local id = def.id
	-- A run the package's last load left under way goes on; one of the server's last start
	-- is over: its animals go and the farm rests, and nothing is owed for it.
	local left = nvf.store.get(run_key(id))
	if type(left) == "table" and left.members ~= nil and left.cell == (def.cell or def.world) and math.abs((left.boot or 0) - started_at()) < 5 then
		left.away = nil
		runs[id] = left
		nvf.log("farm " .. id .. ": the run of " .. table.concat(left.names, ", ") .. " goes on")
	elseif left ~= nil then
		drop_left(id, left, def)
	end
	if def.board and def.board ~= "" then
		nvf.world.terminal(def.board)
	end
	for _, door in def.doors or {} do
		nvf.world.terminal(door)
		doors[string.lower(door)] = id
	end
	if def.offer and def.offer ~= "" then
		nvf.dialogue.gate(def.offer, function(p, _npc)
			return (M.can_take(p, id))
		end)
		nvf.dialogue.on(def.offer, function(p, _npc)
			local ok, why = M.take(p, id)
			if not ok then
				p:notify(why)
			end
		end)
	end
	if def.done and def.done ~= "" then
		nvf.dialogue.gate(def.done, function(p, _npc)
			local due = p:vars().farm_due
			return due ~= nil and due.id == id
		end)
		nvf.dialogue.on(def.done, function(p, _npc)
			local ok, why = M.collect(p)
			if not ok then
				p:notify(why)
			end
		end)
	end
	return def
end

-- The farms listed at the board `reference` (a terminal's Editor ID).
function M.listed(reference)
	local ids = {}
	for _, id in order do
		if farms[id].board ~= nil and string.lower(farms[id].board) == string.lower(reference) then
			table.insert(ids, id)
		end
	end
	return ids
end

-- A board another module opens on its use (the quests' job board, which shows the farms
-- behind a button of its window): the farms open no window of their own there.
local shared = {}
function M.share(reference)
	shared[string.lower(reference)] = true
end

M.title = W.title

-- The listeners and `/farm`: once, after the farms are defined.
function M.start()
	nvf.every(2, look)

	-- Runs in places that are on this server no more.
	for _, key in nvf.store.keys("farm.run:") do
		local id = string.sub(key, #"farm.run:" + 1)
		if farms[id] == nil then
			drop_left(id, nvf.store.get(key), nil)
		end
	end

	nvf.on("activate", function(p, reference)
		if shared[string.lower(reference)] then
			return
		end
		local door = doors[string.lower(reference)]
		if door ~= nil then
			-- Two may be in one cell: the door is of the one the player is clearing.
			local mine = run_of(p.character_id)
			M.door(p, if mine ~= nil and inside(farms[mine], p) then mine else door)
			return
		end
		local ids = {}
		for _, id in order do
			if farms[id].board ~= nil and string.lower(farms[id].board) == string.lower(reference) then
				table.insert(ids, id)
			end
		end
		if #ids > 0 then
			M.board(p, ids)
		end
	end)

	-- The closed cell: only a run's takers (and admins) stay in it.
	nvf.on("cell_enter", function(p, cell, _from)
		local closed = nil
		for _, id in order do
			local def = farms[id]
			if at(def, cell) then
				local mine = run_of(p.character_id)
				if mine == id then
					return
				end
				closed = closed or def
			end
		end
		if closed ~= nil and not p.is_admin then
			put_out(closed, p)
			p:notify(say_of(closed, "closed"))
		end
	end)

	-- A taker who dies is out (it comes back where the server's respawn puts it).
	nvf.on("death", function(p, _killer)
		local id, run = run_of(p.character_id)
		if id ~= nil then
			run.out[p.character_id] = true
			save(id)
			p:notify(say("fell", name_of(farms[id], run)))
		end
	end)

	nvf.command("farm", { help = W.help }, function(p, args, _line)
		local verb, id = args[1], args[2]
		local back = function(text)
			if p then
				p:tell(text)
			else
				nvf.log(text)
			end
		end
		if verb == "reset" and (p == nil or p.is_admin) then
			if farms[id or ""] == nil then
				back(W.unknown)
				return
			end
			close(id, "failed_admin")
			nvf.timer(rest_name(id), nil)
			back(say("reset", farms[id].name))
		elseif p == nil then
			for _, fid in order do
				local state = M.state(fid)
				nvf.log(fid .. ": " .. state)
			end
		elseif verb == "take" and p.is_admin then
			local ok, why = M.take(p, id or "")
			if not ok then
				back(why)
			end
		elseif verb == "leave" then
			local ok, why = M.leave(p)
			if not ok then
				back(why)
			end
		elseif verb == "collect" and p.is_admin then
			local ok, why = M.collect(p)
			if not ok then
				back(why)
			end
		else
			local ids = {}
			for _, fid in order do
				if not farms[fid].hidden then
					table.insert(ids, fid)
				end
			end
			M.board(p, ids)
		end
	end)
end

return M
