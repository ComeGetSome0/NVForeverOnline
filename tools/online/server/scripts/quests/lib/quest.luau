--!nonstrict
-- Quests kept by the server (tools/online/server/scripts/README.md, online-server.md
-- §26.205): a quest is a variable of the character (`p:vars()`, §26.202) and a template
-- that says what moves it, the way FOnline keeps a quest as a number that dialogue demands
-- read and dialogue results write.
--
--   local quest = require("lib/quest")
--   quest.define({
--     id = "gecko_hides", name = "Ten gecko hides", kind = "fetch",
--     item = "GeckoHide", count = 10,
--     offer = "MPQGeckoHidesOffer",   -- a topic (DIAL Editor ID): listed while it can be taken
--     done = "MPQGeckoHidesDone",     -- a topic: listed while the goal is met; choosing it pays
--     need = { quest.level(2) },
--     reward = { caps = 30, xp = 50, items = { { "Stimpak", 1 } }, perks = { "Toughness" } },
--     cooldown = 3600,                -- seconds before it can be taken again (nil: once)
--   })
--
-- Kinds: `fetch` (hold `count` of `item`; taken at the end), `deliver` (the same, and the
-- items are given at the start: `done` is then a topic of whoever receives them), `kill`
-- (`count` kills of `target`, an Editor ID or a list of them, of any creature whose
-- Editor ID has `match` in it (a part or a list of parts), of anything whose shown name
-- is one of `names`, or of spawns tagged `tag`;
-- `party = true` counts a kill for the party's members in the same cell too), `talk`
-- (choose the topic `to`; without `done` that ends the quest at once).
--
-- The topics are optional: `quest.start(p, id)`, `quest.finish(p, id)` and `quest.drop(p,
-- id)` do the same from a terminal's window or a command, and answer `false, why` when the
-- quest's state or its conditions say no. `quest.state(p, id)` is `none`, `taken`,
-- `ready`, `done` or `wait` (its cooldown runs).
--
-- Who may take it is told by its terms too (lib/terms.luau): `level`, `after`, `faction`,
-- `cooldown_shared`, and `group`, `group_min` for a quest that a party does together. Each
-- of the party has such a quest as its own, and those who are near share how it goes: a
-- kill, a word said and a step of a diagram count for all of them, the items are looked for
-- with (and taken from) all of them, and as one turns it in all whose goal is met are paid.

local terms = require("lib/terms")

local M = {}

local quests = {}
local order = {}

-- Kinds of other modules (lib/graph.luau, lib/dungeon.luau), by name: `define(def)`,
-- `begin(p, def)`, `left(p, def)` as it is dropped, `progress(p, def)` (how far: have, of),
-- `words(p, def)` for a line and `objectives(p, def)` for the Pip-Boy. A kind may have too:
--   `able(p, def)`      a condition of its own: true, or false and why
--   `take(p, def, list, opts)`  the taking itself, before the quest is `list`'s: who of them
--                       has taken it, or nil and why nobody has
--   `ask(p, def)`       the offer's topic was chosen: a window of its own instead of the taking
--   `met(p, def)`       whether the goal is met and it is to be turned in
--   `alone = true`      a party's member who has it already is at one of its own: it does not
--                       count among those the party needs
M.kinds = {}

local WORDS = {
	en = {
		unknown = "No such quest",
		already = "You have this quest already",
		done_once = "You have done this quest",
		need_item = "You need %d x %s",
		need_quest = "Another quest comes first",
		need_restart = "This quest opens after the server's next restart",
		need = "You cannot take this quest now",
		left_behind = "%s stays without the quest: %s",
		cannot = "%s: %s",
		not_taken = "You do not have this quest",
		not_ready = "The quest's goal is not met yet",
		taken = "Quest taken: %s",
		progress = "%s: %d of %d",
		ready = "%s: done, go back for your reward",
		ready_at = "%s: you have it all, turn it in (%s)",
		ready_done = "%s: done, turn it in (%s)",
		status_none = "Nothing taken yet: ask about the work",
		finished = "Quest done: %s",
		reward = "Reward: %s",
		dropped = "Quest dropped: %s",
		failed = "Quest failed: %s",
		journal = "Quests",
		nothing = "You have no quests",
		row_taken = "%s (%d of %d)",
		row_ready = "%s (done: go back for your reward)",
		row_wait = "%s (again in %s)",
		close = "Close",
		caps = "%d caps",
		xp = "%d XP",
		perk = "perk %s",
		help = "your quests",
		admin_help = "quest start|finish|drop|reset <id> <player>",
		board = "Jobs",
		board_text = "Take a job, bring what it asks for here and turn it in.",
		board_empty = "No jobs here",
		job_free = "%s: %s (%s)",
		job_taken = "[taken, %d of %d] %s: %s",
		job_ready = "[turn it in] %s (%s)",
		job_wait = "[again in %s] %s",
		job_done = "[done] %s",
		job_closed = "[not for you yet] %s: %s",
		goal_fetch = "%d x %s",
		goal_kill = "kill %d x %s",
		goal_talk = "talk to %s",
		goal_go = "go to: %s",
		goal_use = "use: %s",
		use_need = "you cannot do that yet",
		goal_end = "finish it",
		row_step = "%s: %s",
		take = "Take",
		turn_in = "Turn in",
		drop = "Drop",
		pick = "Pick a line first",
		jobs_help = "the jobs you can take",
		pip_goal = "%s (%d of %d)",
		pip_back = "Go back for your reward",
		pip_back_at = "Go back for your reward: %s",
		pip_where = "Turned in at: %s",
		pip_group = "A quest for a party: do it together.",
	},
	ru = {
		unknown = "Такого квеста нет",
		already = "Этот квест у тебя уже есть",
		done_once = "Ты уже выполнил этот квест",
		need_item = "Нужно %d x %s",
		need_quest = "Сначала выполни другой квест",
		need_restart = "Этот квест откроется после ближайшего restart сервера",
		need = "Сейчас этот квест взять нельзя",
		left_behind = "%s остаётся без квеста: %s",
		cannot = "%s: %s",
		not_taken = "У тебя нет этого квеста",
		not_ready = "Цель квеста ещё не выполнена",
		taken = "Квест взят: %s",
		progress = "%s: %d из %d",
		ready = "%s: выполнено, вернись за наградой",
		ready_at = "%s: всё собрано, можно сдать (%s)",
		ready_done = "%s: выполнено, можно сдать (%s)",
		status_none = "Пока ничего не взято: спроси о работе",
		finished = "Квест выполнен: %s",
		reward = "Награда: %s",
		dropped = "Квест брошен: %s",
		failed = "Квест провален: %s",
		journal = "Квесты",
		nothing = "У тебя нет квестов",
		row_taken = "%s (%d из %d)",
		row_ready = "%s (выполнено: вернись за наградой)",
		row_wait = "%s (снова через %s)",
		close = "Закрыть",
		caps = "%d крышек",
		xp = "%d XP",
		perk = "перк %s",
		help = "твои квесты",
		admin_help = "quest start|finish|drop|reset <id> <игрок>",
		board = "Задания",
		board_text = "Возьми задание, принеси сюда, что просят, и сдай.",
		board_empty = "Здесь заданий нет",
		job_free = "%s: %s (%s)",
		job_taken = "[взято, %d из %d] %s: %s",
		job_ready = "[можно сдать] %s (%s)",
		job_wait = "[снова через %s] %s",
		job_done = "[сделано] %s",
		job_closed = "[пока недоступно] %s: %s",
		goal_fetch = "%d x %s",
		goal_kill = "убить %d x %s",
		goal_talk = "поговорить: %s",
		goal_go = "дойти: %s",
		goal_use = "активировать: %s",
		use_need = "пока это сделать нельзя",
		goal_end = "закончить",
		row_step = "%s: %s",
		take = "Взять",
		turn_in = "Сдать",
		drop = "Бросить",
		pick = "Сначала выбери строку",
		jobs_help = "задания, которые можно взять",
		pip_goal = "%s (%d из %d)",
		pip_back = "Вернуться за наградой",
		pip_back_at = "Вернуться за наградой: %s",
		pip_where = "Сдавать: %s",
		pip_group = "Групповой квест: выполняйте его вместе.",
	},
}
local W = WORDS[nvf.config.lang or "en"] or WORDS.en

local function say(key, ...)
	return string.format(W[key] or key, ...)
end
M.say = say

M.time_words = terms.time_words

local function stage_key(id)
	return "q." .. id
end

local function count_key(id)
	return "q." .. id .. ".n"
end

-- What the quest's cooldown is kept by (`terms`).
local timer_name = stage_key

-- Conditions: functions of the player answering true, or false and why.

M.level = terms.level
M.faction = terms.faction

-- The items made in the editor (items/, §26.310): their names by Editor ID in lower case.
local items = {}
function M.items(names)
	items = names
end

-- An item as players read it: one of the editor's by its name, another by its Editor ID.
function M.item_name(edid)
	return items[string.lower(edid)] or edid
end

function M.has(item, n)
	n = n or 1
	return function(p)
		return p:count(item) >= n, say("need_item", n, M.item_name(item))
	end
end

function M.lacks(item)
	return function(p)
		return p:count(item) == 0, W.need
	end
end

-- The quest `id` was done (once), is taken, or was never taken.
M.done = terms.done

function M.taken(id)
	return function(p)
		return p:vars()[stage_key(id)] == "taken", W.need_quest
	end
end

function M.never(id)
	return function(p)
		return p:vars()[stage_key(id)] == nil, W.need
	end
end

local OPS = {
	["=="] = function(a, b) return a == b end,
	["~="] = function(a, b) return a ~= b end,
	[">="] = function(a, b) return (a or 0) >= b end,
	["<="] = function(a, b) return (a or 0) <= b end,
	[">"] = function(a, b) return (a or 0) > b end,
	["<"] = function(a, b) return (a or 0) < b end,
}

-- A variable of the character (`quest.var("hides", ">=", 3)`), or of the character with
-- an NPC (`quest.pair_var("MPTraderBuster", "known", "==", true)`).
function M.var(name, op, value)
	local f = OPS[op] or OPS["=="]
	return function(p)
		return f(p:vars()[name], value), W.need
	end
end

function M.pair_var(npc, name, op, value)
	local f = OPS[op] or OPS["=="]
	return function(p)
		return f(p:vars(npc)[name], value), W.need
	end
end

-- The game's clock: night is 20:00 to 6:00.
function M.night()
	return function(_p)
		local h = nvf.world.hour()
		return h >= 20 or h < 6, W.need
	end
end

function M.day()
	return function(_p)
		local h = nvf.world.hour()
		return h >= 6 and h < 20, W.need
	end
end

function M.in_party()
	return function(p)
		return p.party ~= nil, W.need
	end
end

function M.all(...)
	local list = { ... }
	return function(p)
		for _, c in list do
			local ok, why = c(p)
			if not ok then
				return false, why
			end
		end
		return true
	end
end

function M.any(...)
	local list = { ... }
	return function(p)
		local last = W.need
		for _, c in list do
			local ok, why = c(p)
			if ok then
				return true
			end
			last = why or last
		end
		return false, last
	end
end

function M.no(c)
	return function(p)
		return not c(p), W.need
	end
end

-- The quest's reward for this player: a table, or a function of the player giving one.
local function reward_of(def, p)
	local r = def.reward
	if type(r) == "function" then
		r = r(p)
	end
	return r or {}
end

-- `offered`: as a board lists it before the quest is done. Of a perk given the server tells
-- the player itself, by the name the game shows it.
local function reward_words(r, offered)
	local parts = {}
	if (r.caps or 0) > 0 then
		table.insert(parts, say("caps", r.caps))
	end
	if (r.xp or 0) > 0 then
		table.insert(parts, say("xp", r.xp))
	end
	for _, it in r.items or {} do
		local n, what = it[2] or it.count or 1, M.item_name(it[1] or it.item)
		table.insert(parts, if n == 1 then what else string.format("%d x %s", n, what))
	end
	for _, perk in if offered then r.perks or {} else {} do
		table.insert(parts, say("perk", perk))
	end
	return table.concat(parts, ", ")
end

-- What was last seen held of a taken quest's item, by character and quest (`watch`).
local seen = {}

-- The words for a goal just met: where to take it, if the quest says (`place`).
local function ready_words(def)
	if def.place then
		-- "You have it all" is for things; a kill or a talk is done.
		return say(if def.kind == "kill" or def.kind == "talk" or def.own then "ready_done" else "ready_at", def.name, def.place)
	end
	return say("ready", def.name)
end

M.ready_words = ready_words

-- Those who do the quest with the player: itself, first, and for a quest of a party's the
-- members near it who have it too.
function M.company(p, def)
	if not def.group or p:vars()[stage_key(def.id)] ~= "taken" then
		return { p }
	end
	local out = {}
	for i, m in terms.company(p) do
		if i == 1 or m:vars()[stage_key(def.id)] == "taken" then
			table.insert(out, m)
		end
	end
	return out
end

-- How many of an item the quest's company has, and taking `n` of them, from the player first.
function M.held(p, def, item)
	local n = 0
	for _, m in M.company(p, def) do
		n += m:count(item) or 0
	end
	return n
end

-- Who of the company gives how many of them: `{ player, item, n }` each, for `M.trade`.
function M.from_held(p, def, item, n)
	local out = {}
	for _, m in M.company(p, def) do
		local k = math.min(n, m:count(item) or 0)
		if k > 0 then
			table.insert(out, { m, item, k })
			n -= k
		end
	end
	return out
end

-- Items out of some and rewards to some, all or nothing (`nvf.exchange`, online-server.md
-- §26.298). `takes`: `{ player, item, n }` each; `gains`: `{ player, reward }`, a reward as a
-- quest's (caps, xp, items, perks), with the variables it leaves too (`vars`, `clear`,
-- `timers`). `on(ok, why)` hears what came of it; nothing has moved when it did not.
function M.trade(why, takes, gains, on)
	local parts, by = {}, {}
	local function part(p)
		local t = by[p.session]
		if t == nil then
			t = { player = p, take = {}, give = {}, perks = {}, caps = 0, xp = 0 }
			by[p.session] = t
			table.insert(parts, t)
		end
		return t
	end
	for _, t in takes do
		table.insert(part(t[1]).take, { t[2], t[3] })
	end
	for _, g in gains do
		local t, r = part(g[1]), g[2]
		t.caps += r.caps or 0
		t.xp += r.xp or 0
		for _, it in r.items or {} do
			table.insert(t.give, { it[1] or it.item, it[2] or it.count or 1 })
		end
		for _, perk in r.perks or {} do
			table.insert(t.perks, perk)
		end
		t.vars, t.clear, t.timers = r.vars or t.vars, r.clear or t.clear, r.timers or t.timers
	end
	nvf.exchange(parts, why, on)
end

local function kills(p, def)
	return p:vars()[count_key(def.id)] or 0
end

-- Whether the goal of a taken quest is met, and how far it is: have, of.
local function goal(p, def)
	if def.own then
		return def.own.met ~= nil and def.own.met(p, def), def.own.progress(p, def)
	end
	if def.kind == "fetch" or def.kind == "deliver" then
		local have = math.min(M.held(p, def, def.item), def.count)
		return have >= def.count, have, def.count
	elseif def.kind == "kill" then
		local n = math.min(kills(p, def), def.count)
		return n >= def.count, n, def.count
	end
	local n = if p:vars()[count_key(def.id)] then 1 else 0
	return n == 1, n, 1
end

-- `none`, `taken`, `ready`, `done` or `wait`; then how far (have, of), or the seconds left
-- and whether others' taking it is all that the player waits for.
function M.state(p, id)
	local def = quests[id]
	if def == nil then
		return "none"
	end
	local stage = p:vars()[stage_key(id)]
	if stage == "taken" then
		local met, have, of = goal(p, def)
		return if met then "ready" else "taken", have, of
	elseif stage == "done" then
		return "done"
	end
	local left, shared = terms.wait(p, timer_name(id), def)
	if left ~= nil then
		return "wait", left, shared
	end
	return "none"
end

-- The items of the editor's own that the quest asks for or gives, by Editor ID.
local function own_items(def)
	local out, seen_of = {}, {}
	local function add(what)
		if type(what) == "string" and items[string.lower(what)] ~= nil and not seen_of[what] then
			seen_of[what] = true
			table.insert(out, what)
		end
	end
	local function all(list)
		for _, it in list or {} do
			add(it[1] or it.item)
		end
	end
	local function of(t)
		add(t.item)
		for _, k in { "items", "has", "take", "give" } do
			if type(t[k]) == "table" then
				all(t[k])
			end
		end
	end
	of(def)
	if type(def.reward) == "table" then
		all(def.reward.items)
	end
	for _, node in def.nodes or {} do
		of(node)
		for _, a in node.answers or {} do
			of(a)
		end
	end
	return out
end

-- An item just published is in the game from the server's next start on: until then nobody
-- takes a quest that needs it. (An answer nobody knows yet, nil, holds nothing back.)
local function waits_for_restart(def)
	for _, item in def.own_items or {} do
		if nvf.world.has_item(item) == false then
			if not def.waits then
				def.waits = true
				nvf.log(string.format("the quest %s waits for the server's restart: %s is not in the game yet", def.id, item))
			end
			return true
		end
	end
	return false
end

-- Whether the player itself may take the quest: true, or false, why, and which of its terms
-- says so (true for one who has it).
local function able(p, def)
	local state = M.state(p, def.id)
	if state == "taken" or state == "ready" then
		return false, W.already, true
	elseif state == "done" then
		return false, W.done_once
	end
	if waits_for_restart(def) then
		return false, W.need_restart
	end
	local ok, why, term = terms.check(p, timer_name(def.id), def)
	if not ok then
		return false, why, term
	end
	for _, c in def.need or {} do
		ok, why = c(p)
		if not ok then
			return false, why or W.need
		end
	end
	if def.own and def.own.able then
		return def.own.able(p, def)
	end
	return true
end

-- Who takes the quest as the player does (`terms.gather`); `also(m)`: what else is asked of
-- the others (the notice board's own wait).
local function gather(p, def, also)
	return terms.gather(p, def, function(m)
		local ok, why, term = able(m, def)
		if ok and also ~= nil then
			ok, why = also(m)
		end
		return ok, why, term == true and not (def.own and def.own.alone)
	end)
end

-- Whether the player may take the quest now, with its party if it is a party's: true, or
-- false, why, and which term says so. Reads only, so a topic's gate may ask it.
function M.can_take(p, id)
	local def = quests[id]
	if def == nil then
		return false, W.unknown
	end
	local ok, why, term = able(p, def)
	if not ok then
		return false, why, term
	end
	local list, no = gather(p, def)
	if list == nil then
		return false, no, "group"
	end
	return true
end

-- `can_take` for the topic that offers the quest. One that is not listed for want of a
-- party or a faction, or because others took it, would leave the player guessing: it is
-- told, once in a while. (A gate may only answer: the word goes after it.)
local TOLD = { group = true, faction = true, shared = true }
local TOLD_AGAIN = 120
local told = {}
function M.offered(p, id)
	local ok, why, term = M.can_take(p, id)
	if not ok and TOLD[term] then
		local key, now = p.character_id .. "/" .. id, nvf.time.uptime()
		if told[key] == nil or now - told[key] >= TOLD_AGAIN then
			told[key] = now
			nvf.after(0, function()
				p:notify(say("cannot", quests[id].name, why))
			end)
		end
	end
	return ok
end

-- `opts` (all optional): `also(m)`, a condition more for each who takes it; the rest is for
-- a kind's own `take`.
function M.start(p, id, opts)
	opts = opts or {}
	local ok, why = M.can_take(p, id)
	if ok and opts.also ~= nil then
		ok, why = opts.also(p)
	end
	if not ok then
		return false, why
	end
	local def = quests[id]
	local list, no, behind = gather(p, def, opts.also)
	if list ~= nil and def.own and def.own.take then
		list, no = def.own.take(p, def, list, opts)
	end
	if list == nil then
		return false, no
	end
	for _, b in behind do
		p:tell(say("left_behind", b[1].name, b[2]))
		b[1]:notify(say("cannot", def.name, b[2]))
	end
	terms.begin(list, timer_name(id), def)
	for _, m in list do
		local v = m:vars()
		v[stage_key(id)] = "taken"
		v[count_key(id)] = nil
		if seen[m.character_id] then
			seen[m.character_id][id] = nil
		end
	end
	-- A party's parcel is one: its taker has it.
	if def.kind == "deliver" then
		p:give(def.item, def.count, "quest " .. id)
	end
	for _, m in list do
		m:notify(say("taken", def.name))
		if def.text and def.text.taken then
			m:tell(def.text.taken)
		end
		if def.own then
			def.own.begin(m, def)
		end
		if def.on_start then
			def.on_start(m)
		end
		nvf.log(m.name .. " took the quest " .. id)
	end
	return true
end

-- Turn it in: true, or false and why. The pay comes a frame later, once the exchange is made;
-- `after`, if any, is called then.
function M.finish(p, id, after)
	local def = quests[id]
	if def == nil then
		return false, W.unknown
	end
	local state = M.state(p, id)
	if state ~= "ready" then
		return false, if state == "taken" then W.not_ready else W.not_taken
	end
	-- Those of its company who are done too, before the items go.
	local done = {}
	for i, m in M.company(p, def) do
		if i == 1 or M.state(m, id) == "ready" then
			table.insert(done, m)
		end
	end
	local takes = if def.kind == "fetch" or def.kind == "deliver" then M.from_held(p, def, def.item, def.count) else {}
	local ends = {}
	for _, m in done do
		table.insert(ends, { m, reward_of(def, m) })
	end
	M.settle(def, ends, takes, {}, function(ok, _why)
		if not ok then
			p:notify(W.not_ready)
		end
		if after ~= nil then
			nvf.after(0, after)
		end
	end)
	return true
end

-- The words and the rest of a quest that is done and paid `r`.
local function closed(p, def, r)
	if def.cooldown and def.cooldown > 0 then
		terms.finish(p, timer_name(def.id), def)
	end
	p:notify(say("finished", def.name))
	local words = reward_words(r)
	if words ~= "" then
		p:tell(say("reward", words))
	end
	if def.text and def.text.done then
		p:tell(def.text.done)
	end
	if def.on_done then
		def.on_done(p)
	end
	nvf.log(p.name .. " finished the quest " .. def.id)
end

-- The quest is done for each of `ends` (`{ player, reward }`): what is taken for it, every
-- reward and the quest's own variables (done for good, or its cooldown runs) are one exchange,
-- so it is paid once and only for what was taken; refused, all have the quest as before.
-- `gains`: more that some get with it (`M.trade`). `on(ok, why)`, if any, hears of it first.
function M.settle(def, ends, takes, gains, on)
	local id = def.id
	local all = table.clone(gains)
	for _, e in ends do
		local r = table.clone(e[2])
		if def.cooldown and def.cooldown > 0 then
			r.clear = { count_key(id), stage_key(id) }
			r.timers = { [timer_name(id)] = def.cooldown }
		else
			r.clear = { count_key(id) }
			r.vars = { [stage_key(id)] = "done" }
		end
		table.insert(all, { e[1], r })
	end
	M.trade("quest " .. id, takes, all, function(ok, why)
		if on ~= nil then
			on(ok, why)
		end
		if not ok then
			nvf.warn("the quest " .. id .. " of " .. ends[1][1].name .. " is not turned in: " .. why)
			return
		end
		for _, e in ends do
			closed(e[1], def, e[2])
		end
	end)
end

function M.complete(p, def, r)
	M.settle(def, { { p, r } }, {}, {}, nil)
end

-- Give a taken quest up (what `deliver` gave is taken back, as far as it is still held).
-- `word`: what is said of it (`failed`), when it was not given up.
function M.drop(p, id, word)
	local def = quests[id]
	if def == nil then
		return false, W.unknown
	end
	local v = p:vars()
	if v[stage_key(id)] ~= "taken" then
		return false, W.not_taken
	end
	if def.kind == "deliver" then
		local have = math.min(p:count(def.item) or 0, def.count)
		if have > 0 then
			p:take(def.item, have, "quest " .. id .. " dropped")
		end
	end
	if def.own then
		def.own.left(p, def)
	end
	v[stage_key(id)] = nil
	v[count_key(id)] = nil
	terms.drop(p, timer_name(id))
	p:notify(say(word or "dropped", def.name))
	return true
end

-- Forget everything the character has of the quest (an admin's tool).
function M.reset(p, id)
	local v = p:vars()
	v[stage_key(id)] = nil
	v[count_key(id)] = nil
	terms.forget(p, timer_name(id))
end

-- Whether a quest of this id is defined.
function M.exists(id)
	return quests[id] ~= nil
end

-- `reset`, when there is something to forget (a quest taken out of the server).
function M.forget(p, id)
	local v = p:vars()
	if v[stage_key(id)] ~= nil or v[count_key(id)] ~= nil or p:timer_left(timer_name(id)) ~= nil then
		M.reset(p, id)
		nvf.log(p.name .. "'s quest " .. id .. " is no longer on this server: forgotten")
	end
end

M.stage_key = stage_key
M.count_key = count_key

local function matches(def, victim)
	if def.tag ~= nil then
		return victim.tag == def.tag
	end
	local e = string.lower(victim.edid or "")
	for _, t in def.targets do
		if t == e then
			return true
		end
	end
	-- `match`: a part of the Editor ID, for a kind of creature whose placed and levelled
	-- forms are many ("gecko": VCrTier1GeckoSmall, NVCrFireGecko...).
	for _, part in def.matches do
		if string.find(e, part, 1, true) ~= nil then
			return true
		end
	end
	-- By the name shown: one word for the dozens of bases a creature has in the data.
	local n = string.lower(victim.name or "")
	for _, t in def.names_lower do
		if t == n then
			return true
		end
	end
	return false
end

M.matches = matches

-- What is killed, in the letters `matches` compares.
function M.victims(def)
	local t = if type(def.target) == "table" then def.target else { def.target }
	def.targets = {}
	for _, e in t do
		table.insert(def.targets, string.lower(e))
	end
	local m = if type(def.match) == "table" then def.match else { def.match }
	def.matches = {}
	for _, part in m do
		assert(type(part) == "string" and #part >= 3, "quest.define: " .. def.id .. ": a match of 3 letters at least")
		table.insert(def.matches, string.lower(part))
	end
	def.names_lower = {}
	for _, n in def.names or {} do
		table.insert(def.names_lower, string.lower(n))
	end
end

local function credit(p, def)
	local v = p:vars()
	if v[stage_key(def.id)] ~= "taken" then
		return
	end
	local n = v[count_key(def.id)] or 0
	if n >= def.count then
		return
	end
	n += 1
	v[count_key(def.id)] = n
	if n >= def.count then
		p:notify(ready_words(def))
	else
		p:notify(say("progress", def.name, n, def.count))
	end
end

-- A `fetch` quest tells how it goes as its items come in, as a `kill` one does by its
-- kills: what each player holds is looked at every few seconds (no event tells of an item).
-- The first look at a quest only notes the count, and a count that falls says nothing.
local function watch()
	local here = {}
	for _, p in nvf.players.all() do
		if p.ready and not p.dead and p.character_id ~= nil then
			local mine = seen[p.character_id] or {}
			here[p.character_id] = mine
			local v = p:vars()
			for _, id in order do
				local def = quests[id]
				if def.kind == "fetch" and v[stage_key(id)] == "taken" then
					local n = math.min(M.held(p, def, def.item), def.count)
					local was = mine[id]
					mine[id] = n
					if was ~= nil and n > was then
						p:notify(if n >= def.count then ready_words(def) else say("progress", def.name, n, def.count))
					elseif was == nil and n >= def.count then
						p:notify(ready_words(def))
					end
				else
					mine[id] = nil
				end
			end
		end
	end
	seen = here
end
nvf.every(4, watch)

nvf.on("kill", function(killer, victim)
	if killer == nil then
		return
	end
	for _, id in order do
		local def = quests[id]
		if def.kind == "kill" and matches(def, victim) then
			credit(killer, def)
			if def.group then
				for i, m in terms.company(killer) do
					if i > 1 then
						credit(m, def)
					end
				end
			elseif def.party and killer.party ~= nil then
				for _, m in killer:party_members() do
					if m.character_id ~= killer.character_id and m.cell == killer.cell then
						credit(m, def)
					end
				end
			end
		end
	end
end)

function M.define(def)
	assert(type(def.id) == "string" and #def.id >= 1 and #def.id <= 40, "quest.define: an id of 1 to 40 bytes")
	assert(quests[def.id] == nil, "quest.define: " .. def.id .. " is defined twice")
	def.name = def.name or def.id
	def.kind = def.kind or "talk"
	def.count = def.count or 1
	if def.kind == "fetch" or def.kind == "deliver" then
		assert(type(def.item) == "string", "quest.define: " .. def.id .. " names its item")
	elseif def.kind == "kill" then
		assert(def.target ~= nil or def.tag ~= nil or def.match ~= nil or def.names ~= nil, "quest.define: " .. def.id .. " names its target, match, names or tag")
		M.victims(def)
	elseif M.kinds[def.kind] ~= nil then
		def.own = M.kinds[def.kind]
	elseif def.kind == "talk" then
		assert(type(def.to) == "string", "quest.define: " .. def.id .. " names the topic `to`")
	else
		error("quest.define: " .. def.id .. " is of no kind: fetch, deliver, kill, talk, graph or dungeon")
	end
	if def.own then
		def.own.define(def)
	end
	def.own_items = own_items(def)
	quests[def.id] = def
	table.insert(order, def.id)
	local id = def.id
	if def.offer then
		nvf.dialogue.gate(def.offer, function(p, _npc)
			return M.offered(p, id)
		end)
		nvf.dialogue.on(def.offer, function(p, _npc)
			if def.own and def.own.ask then
				def.own.ask(p, def)
				return
			end
			local ok, why = M.start(p, id)
			if not ok then
				p:notify(why)
			end
		end)
	end
	if def.kind == "talk" then
		nvf.dialogue.gate(def.to, function(p, _npc)
			return p:vars()[stage_key(id)] == "taken" and p:vars()[count_key(id)] == nil
		end)
		nvf.dialogue.on(def.to, function(p, _npc)
			local v = p:vars()
			if v[stage_key(id)] ~= "taken" then
				return
			end
			for _, m in M.company(p, def) do
				local w = m:vars()
				if w[count_key(id)] == nil then
					w[count_key(id)] = 1
					if def.done then
						m:notify(ready_words(def))
					end
				end
			end
			if not def.done then
				M.finish(p, id)
			end
		end)
	end
	if def.done then
		nvf.dialogue.gate(def.done, function(p, _npc)
			return (M.state(p, id)) == "ready"
		end)
		nvf.dialogue.on(def.done, function(p, _npc)
			local ok, why = M.finish(p, id)
			if not ok then
				p:notify(why)
			end
		end)
	end
	return def
end

-- The player's quests as lines: those taken, and those waiting for their cooldown.
function M.lines(p)
	local out = {}
	for _, id in order do
		local def = quests[id]
		local state, a, b = M.state(p, id)
		if state == "wait" and b then
			-- Others have it: no quest of this player's.
		elseif state == "taken" and def.own then
			table.insert(out, say("row_step", def.name, def.own.words(p, def)))
		elseif state == "taken" then
			table.insert(out, say("row_taken", def.name, a, b))
		elseif state == "ready" then
			table.insert(out, say("row_ready", def.name))
		elseif state == "wait" then
			table.insert(out, say("row_wait", def.name, M.time_words(a)))
		end
	end
	-- What other modules have under way (the notice board's quest, a farm's run).
	for _, q in M.pipboy_others(p) do
		if q.state == "running" then
			local left = {}
			for _, o in q.objectives or {} do
				if not o.done then
					table.insert(left, o.text)
				end
			end
			table.insert(out, q.name .. ": " .. table.concat(left, "; "))
		end
	end
	return out
end

-- What a quest asks for, in words: `about` if the quest has one, else made of its goal
-- (`item_name` and `target_name` are the words for the item and the target; the Editor ID
-- stands in for a name the quest does not give).
local function goal_words(def)
	if def.about then
		return def.about
	elseif def.own then
		return def.name
	elseif def.kind == "fetch" or def.kind == "deliver" then
		return say("goal_fetch", def.count, def.item_name or M.item_name(def.item))
	elseif def.kind == "kill" then
		return say("goal_kill", def.count, def.target_name or def.tag or table.concat(if #def.targets > 0 then def.targets elseif #def.matches > 0 then def.matches else def.names or {}, ", "))
	end
	return say("goal_talk", def.target_name or def.to)
end

-- A quest as a board's line, for this player.
local function job_line(p, def)
	local state, a, b = M.state(p, def.id)
	local pay = reward_words(reward_of(def, p), true)
	if state == "taken" then
		return say("job_taken", a, b, def.name, goal_words(def))
	elseif state == "ready" then
		return say("job_ready", def.name, pay)
	elseif state == "wait" then
		return say("job_wait", M.time_words(a), def.name)
	elseif state == "done" then
		return say("job_done", def.name)
	end
	local ok, why = M.can_take(p, def.id)
	if not ok then
		return say("job_closed", def.name, why)
	end
	return say("job_free", def.name, goal_words(def), pay)
end

-- A job board: the quests `ids` (all those with a `board`, left out) as a window's lines,
-- each with its state for this player, taken and turned in there. For quests no NPC's
-- topic gives: a terminal (`quest.boards`), or `/jobs`.
-- More buttons of a board's window, by its terminal: `open(p)` is called on a press (the
-- farms listed at the same board, main.luau).
local more = {}
function M.board_button(terminal, id, label, open)
	local k = string.lower(terminal)
	more[k] = more[k] or {}
	table.insert(more[k], { id = id, label = label, open = open })
end

function M.board(p, ids, title, extra)
	if ids == nil then
		ids = {}
		for _, id in order do
			if quests[id].board then
				table.insert(ids, id)
			end
		end
	end
	local list = {}
	for _, id in ids do
		table.insert(list, job_line(p, quests[id]))
	end
	local buttons = { { id = "take", label = W.take }, { id = "finish", label = W.turn_in }, { id = "drop", label = W.drop } }
	for _, e in extra or {} do
		table.insert(buttons, { id = e.id, label = e.label })
	end
	table.insert(buttons, { id = "close", label = W.close })
	p:window({
		id = "jobs",
		title = title or W.board,
		text = if #list == 0 then W.board_empty else W.board_text,
		list = list,
		buttons = buttons,
		on = function(q, button, selected, _input)
			if button == "close" then
				return
			end
			for _, e in extra or {} do
				if e.id == button then
					e.open(q)
					return
				end
			end
			local id = selected and ids[selected]
			if id == nil then
				q:notify(W.pick)
				M.board(q, ids, title, extra)
				return
			end
			local ok, why
			if button == "take" then
				ok, why = M.start(q, id)
			elseif button == "finish" then
				ok, why = M.finish(q, id, function()
					M.board(q, ids, title, extra)
				end)
				if ok then
					return
				end
			elseif button == "drop" then
				ok, why = M.drop(q, id)
			end
			if ok == false then
				q:notify(why)
			end
			-- The board again, with the job's new state: the press closed the window.
			M.board(q, ids, title, extra)
		end,
	})
end

-- A giver's topic on how its quests stand: `ids` are its quests. It is listed once the
-- player has one of them taken or waiting, so a giver with nothing new to offer still has
-- something to say (a greeting with no topic after it closes the conversation).
function M.status_topic(topic, ids)
	nvf.dialogue.gate(topic, function(p, _npc)
		for _, id in ids do
			if M.state(p, id) ~= "none" then
				return true
			end
		end
		return false
	end)
	nvf.dialogue.on(topic, function(p, _npc)
		local any = false
		for _, id in ids do
			local def = quests[id]
			local state, a, b = M.state(p, id)
			local line = nil
			if state == "taken" and def.own then
				line = say("row_step", def.name, def.own.words(p, def))
			elseif state == "taken" then
				line = say("progress", def.name, a, b)
			elseif state == "ready" then
				line = ready_words(def)
			elseif state == "wait" then
				line = say("row_wait", def.name, M.time_words(a))
			end
			if line ~= nil then
				any = true
				p:notify(line)
				p:tell(line)
			end
		end
		if not any then
			p:notify(W.status_none)
		end
	end)
end

-- The boards of the world: `{ goodsprings = { terminal = "EditorID", name = "..." } }`. A
-- quest whose `board` is a board's key is listed at that board's terminal (its use is
-- heard in place of its own screen). `/jobs`, when `command` is true, opens every board's
-- quests anywhere: for a server with no board placed yet.
function M.boards(boards, command)
	local by_terminal = {}
	for key, b in boards or {} do
		if type(b.terminal) == "string" and b.terminal ~= "" then
			nvf.world.terminal(b.terminal)
			by_terminal[string.lower(b.terminal)] = { key = key, name = b["name_" .. (nvf.config.lang or "en")] or b.name, terminal = string.lower(b.terminal) }
		end
	end
	local function open(p, b)
		local ids = {}
		for _, id in order do
			if quests[id].board == b.key then
				table.insert(ids, id)
			end
		end
		M.board(p, ids, b.name, b.terminal and more[b.terminal])
	end
	-- A board can also be a line of an NPC's dialogue: `topic` is that topic's Editor ID.
	for key, b in boards or {} do
		if type(b.topic) == "string" and b.topic ~= "" then
			local board = { key = key, name = b["name_" .. (nvf.config.lang or "en")] or b.name, terminal = if type(b.terminal) == "string" and b.terminal ~= "" then string.lower(b.terminal) else nil }
			nvf.dialogue.on(b.topic, function(p, _npc)
				open(p, board)
			end)
		end
	end
	nvf.on("activate", function(p, reference)
		local b = by_terminal[string.lower(reference)]
		if b ~= nil then
			open(p, b)
		end
	end)
	if command then
		nvf.command("jobs", { help = W.jobs_help }, function(p, _args, _line)
			if p ~= nil then
				M.board(p)
			end
		end)
	end
end

-- The player's quests as its Pip-Boy lists them (online-server.md §26.218): those taken
-- (running, the goal and how far, then "go back" once it is met), and those done or
-- waiting for their cooldown (completed). Other modules add theirs (`M.pipboy_part`). An
-- objective's `at` is marked on the maps and the compass (§26.277): `place_at` is where the
-- quest is turned in, `goal_at` who a `talk` is told to.
local pipboy_parts = {}

function M.pipboy_part(fn)
	table.insert(pipboy_parts, fn)
end

function M.pipboy_others(p)
	local out = {}
	for _, part in pipboy_parts do
		for _, q in part(p) or {} do
			table.insert(out, q)
		end
	end
	return out
end

function M.pipboy(p)
	local out = {}
	for _, id in order do
		local def = quests[id]
		local state, a, b = M.state(p, id)
		local text = if def.place then say("pip_where", def.place) else ""
		local group = if def.group then W.pip_group else ""
		if def.group then
			text = if text == "" then group else group .. " " .. text
		end
		if state == "wait" and b then
			-- Others have it: no quest of this player's.
		elseif state == "taken" and def.own then
			table.insert(out, { id = id, name = def.name, text = group, state = "running", objectives = def.own.objectives(p, def) })
		elseif state == "taken" or state == "ready" then
			local objectives = if def.own then def.own.objectives(p, def) else { { text = say("pip_goal", goal_words(def), a, b), done = state == "ready", at = def.goal_at } }
			if state == "ready" then
				table.insert(objectives, { text = if def.place then say("pip_back_at", def.place) else W.pip_back, done = false, at = def.place_at })
			end
			table.insert(out, { id = id, name = def.name, text = text, state = "running", objectives = objectives })
		elseif state == "done" or state == "wait" then
			table.insert(out, { id = id, name = def.name, text = text, state = "completed", objectives = { { text = goal_words(def), done = true } } })
		end
	end
	for _, q in M.pipboy_others(p) do
		table.insert(out, q)
	end
	return out
end

-- A place as a string: a reference's Editor ID, an NPC's, or a spot.
local function at_key(at)
	if type(at) ~= "table" then
		return tostring(at or "")
	end
	return at.npc or string.format("%s %.0f %.0f %.0f %s", at.cell or "", at.x or 0, at.y or 0, at.z or 0, if at.tag then at.tag .. tostring(nvf.world.alive(at.tag)) else "")
end

-- The list as one string, to tell a change.
local function pipboy_key(list)
	local parts = {}
	for _, q in list do
		table.insert(parts, q.id .. "\1" .. q.name .. "\1" .. (q.text or "") .. "\1" .. q.state)
		for _, o in q.objectives or {} do
			table.insert(parts, o.text .. (if o.done then "\2" else "\3" .. at_key(o.at) .. "\3"))
		end
	end
	return table.concat(parts, "\4")
end

-- What each player's Pip-Boy was last sent, by character (`player_ready` sends it anew).
local pipboy_sent = {}

local function pipboy_sync()
	local here = {}
	for _, p in nvf.players.all() do
		if p.ready and p.character_id ~= nil then
			local list = M.pipboy(p)
			local key = pipboy_key(list)
			if pipboy_sent[p.character_id] ~= key then
				p:journal(list)
			end
			here[p.character_id] = key
		end
	end
	pipboy_sent = here
end
nvf.every(2, pipboy_sync)
nvf.on("player_ready", function(p)
	if p.character_id ~= nil then
		pipboy_sent[p.character_id] = nil
	end
end)

function M.journal(p)
	local lines = M.lines(p)
	p:window({
		id = "quests",
		title = W.journal,
		text = if #lines == 0 then W.nothing else "",
		list = lines,
		buttons = { { id = "close", label = W.close } },
	})
end

-- `/quests` (the journal) and, for admins, `/quest start|finish|drop|reset <id> <player>`.
function M.commands()
	nvf.command("quests", { help = W.help }, function(p, _args, _line)
		if p == nil then
			nvf.log(table.concat(order, ", "))
		else
			M.journal(p)
		end
	end)
	nvf.command("quest", { admin = true, help = W.admin_help }, function(p, args, _line)
		local verb, id, name = args[1], args[2], args[3]
		local on = if name then nvf.players.get(name) else p
		local say_back = function(text)
			if p then
				p:tell(text)
			else
				nvf.log(text)
			end
		end
		if on == nil or id == nil or quests[id] == nil then
			say_back(W.admin_help)
			return
		end
		local ok, why = true, nil
		if verb == "start" then
			ok, why = M.start(on, id)
		elseif verb == "finish" then
			ok, why = M.finish(on, id)
		elseif verb == "drop" then
			ok, why = M.drop(on, id)
		elseif verb == "reset" then
			M.reset(on, id)
			terms.free(timer_name(id))
		else
			ok, why = false, W.admin_help
		end
		say_back(if ok then verb .. " " .. id .. ": ok" else verb .. " " .. id .. ": " .. tostring(why))
	end)
end

return M
