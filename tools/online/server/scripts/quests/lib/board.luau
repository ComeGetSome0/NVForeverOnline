--!nonstrict
-- The notice board (online-server.md §26.231): one terminal with five kinds of work, of
-- which a player has one at a time; taking any of them holds the whole board for that player
-- for `cooldown` seconds (an hour), finished, lost or given up alike.
--
--   Courier     a parcel for an NPC, by a time. The parcel is an item like any other: it
--               falls with everything else when its bearer dies, and may be fetched back.
--               One order a difficulty, by how far the NPC is; the pay grows with the way.
--               Handed over by coming up to the NPC, and paid there.
--   Warehouse   one of five kinds (ammunition, medicine, weapons, armour, parts) at a
--               difficulty: the taker and its party are moved into a closed place full of
--               armed people and of that kind's loot (farm.luau runs it), paid as it is cleared.
--   Meat, hide  what one creature leaves. The board asks for one creature an hour, the same
--               for every player whatever its level; the harder the creature, the better paid.
--   Rare item   the same, for one item an hour.
--
-- The closed dungeons of the quest editor that say so (lib/dungeon.luau) are a line of it
-- too: each has its own difficulties, pay and wait, and holds the board like the rest.
--
-- Difficulties open with the character's level. A quest taken keeps what it asked and pays
-- when the hour turns. Everything is in the files of board/; nothing here names
-- a form. State: the character's variable `board` (the courier's or the bringer's quest) and
-- its kept timer `board` (the cooldown); a warehouse is the farm run the player is in.

local quest = require("lib/quest")
local farm = require("lib/farm")
local dungeon = require("lib/dungeon")

local M = {}

local WORDS = {
	en = {
		title = "Notice board",
		text_free = "One job at a time. Taking any of them closes the board to you for %s.",
		text_wait = "You can take a new job in %s.",
		text_active = "Your job: %s",
		take = "Take",
		choose = "Choose",
		turn_in = "Turn in",
		drop = "Give up",
		back = "Back",
		close = "Close",
		pick = "Pick a line first",
		already = "You have a job already: finish it or give it up",
		wait = "The board has work for you again in %s",
		dead = "Come back to life first",
		nothing = "You have no job to turn in",
		none = "You have no job",
		not_here = "Not enough yet: %s",
		in_ware = "You are clearing a warehouse: its door takes you out",
		in_dungeon = "You are clearing a closed place",
		courier = "Courier: a parcel, by a time",
		courier_title = "Courier",
		courier_text = "The parcel falls with your things if you die. Farther is better paid.",
		courier_goal = "Take the parcel to %s (%s), %s left",
		courier_line = "%s: %s, %s, %.1f km, %s, %s",
		courier_none = "%s: no order this hour",
		ware = "Clear a warehouse",
		ware_none = "Clear a warehouse: none open yet",
		ware_title = "Which warehouse?",
		ware_text = "You and your party beside you are taken there. Loot is yours.",
		ware_tier_text = "Harder: stronger enemies, better loot, more pay.",
		ware_line = "%s: %d-%d enemies, %s",
		ware_busy = "Every warehouse is taken: one is free in %s",
		locked = "[level %d] %s",
		need_level = "You need level %d",
		meat = "Meat: %d x %s (%s)",
		hide = "Hide: %d x %s (%s)",
		rare = "Rare item: %d x %s (%s)",
		meat_name = "Meat",
		hide_name = "Hide",
		rare_name = "Rare item",
		empty = "%s: nothing asked for",
		bring_goal = "Bring %d x %s (%d of %d)",
		bring_back = "Turn it in at the notice board",
		bring_ready = "%s: you have it all, turn it in at the notice board",
		progress = "%s: %d of %d",
		taken = "Job taken: %s",
		dropped = "Job given up: %s",
		paid = "Job done: %s. Reward: %s",
		parcel = "Parcel for %s, %s. You have %s.",
		parcel_lost = "You do not have the parcel: if you died it is with your things",
		parcel_time = "%s left for the parcel to %s",
		parcel_late = "Too late: the parcel for %s is not wanted any more",
		parcel_away = "%s cannot take the parcel now",
		caps = "%d caps",
		xp = "%d XP",
		admin_help = "board free|show <player>",
	},
	ru = {
		title = "Доска объявлений",
		text_free = "Одно задание за раз. Взяв любое, ты закрываешь себе доску на %s.",
		text_wait = "Новое задание можно взять через %s.",
		text_active = "Твоё задание: %s",
		take = "Взять",
		choose = "Выбрать",
		turn_in = "Сдать",
		drop = "Отказаться",
		back = "Назад",
		close = "Закрыть",
		pick = "Сначала выбери строку",
		already = "У тебя уже есть задание: выполни его или откажись",
		wait = "Доска снова даст тебе работу через %s",
		dead = "Сначала вернись к жизни",
		nothing = "Тебе нечего сдавать",
		none = "У тебя нет задания",
		not_here = "Пока не хватает: %s",
		in_ware = "Ты зачищаешь склад: выход через его дверь",
		in_dungeon = "Ты зачищаешь закрытое место",
		courier = "Курьер: доставить посылку к сроку",
		courier_title = "Курьер",
		courier_text = "Если погибнешь, посылка выпадет вместе с вещами. Дальше - дороже.",
		courier_goal = "Отнести посылку: %s (%s), осталось %s",
		courier_line = "%s: %s, %s, %.1f км, %s, %s",
		courier_none = "%s: в этот час заказов нет",
		ware = "Зачистка склада",
		ware_none = "Зачистка склада: пока ни один не открыт",
		ware_title = "Какой склад?",
		ware_text = "Тебя и группу рядом перенесёт туда. Весь лут твой.",
		ware_tier_text = "Сложнее - сильнее враги, лучше лут, больше награда.",
		ware_line = "%s: врагов %d-%d, %s",
		ware_busy = "Все склады заняты: свободный будет через %s",
		locked = "[уровень %d] %s",
		need_level = "Нужен уровень %d",
		meat = "Мясо: %d x %s (%s)",
		hide = "Шкура: %d x %s (%s)",
		rare = "Редкость: %d x %s (%s)",
		meat_name = "Мясо",
		hide_name = "Шкура",
		rare_name = "Редкий предмет",
		empty = "%s: сейчас ничего не нужно",
		bring_goal = "Принести %d x %s (%d из %d)",
		bring_back = "Сдать на доске объявлений",
		bring_ready = "%s: всё собрано, сдай на доске объявлений",
		progress = "%s: %d из %d",
		taken = "Задание взято: %s",
		dropped = "Задание брошено: %s",
		paid = "Задание выполнено: %s. Награда: %s",
		parcel = "Посылка: %s, %s. У тебя %s.",
		parcel_lost = "Посылки у тебя нет: если ты погиб, она лежит с твоими вещами",
		parcel_time = "Осталось %s, чтобы отнести посылку: %s",
		parcel_late = "Поздно: посылка (%s) больше не нужна",
		parcel_away = "%s сейчас не может принять посылку",
		caps = "%d крышек",
		xp = "%d XP",
		admin_help = "board free|show <игрок>",
	},
}
local LANG = nvf.config.lang or "en"
local W = WORDS[LANG] or WORDS.en

local function say(key, ...)
	return string.format(W[key] or key, ...)
end

-- A row's words in the server's language (`name_ru` where there is one).
local function words(row, key)
	return row[key .. "_" .. LANG] or row[key]
end

local time_words = quest.time_words
local HOLD = "board"
local cfg = nil
local places = {}

local function pay_words(caps, xp)
	return say("caps", caps) .. ", " .. say("xp", xp)
end

-- A number from words, the same at every start of the server.
local function hash(text)
	local h = 2166136261
	for i = 1, #text do
		h = bit32.bxor(h, string.byte(text, i))
		-- times 16777619, kept to 32 bits without losing the low ones
		h = (h % 65536 * 16777619 + (math.floor(h / 65536) * 16777619 % 65536) * 65536) % 4294967296
	end
	return h
end

local function hour_now()
	return math.floor(nvf.time.real() / cfg.rotate)
end

-- The numbers 1 to `n` in the order of round `round`: every row comes once a round.
local function shuffled(n, kind, round)
	local out = {}
	for i = 1, n do
		out[i] = i
	end
	for i = n, 2, -1 do
		local j = hash(kind .. ":" .. round .. ":" .. i) % i + 1
		out[i], out[j] = out[j], out[i]
	end
	return out
end

-- The row a kind asks for in hour `hour`: drawn, the same for every player and after a
-- restart, and never the one of the hour before.
function M.row_of(kind, hour)
	local rows = cfg[kind]
	local n = #rows
	if n <= 1 then
		return rows[1]
	end
	local round = math.floor(hour / n)
	local now = shuffled(n, kind, round)
	local before = shuffled(n, kind, round - 1)
	if now[1] == before[n] then
		now[1], now[2] = now[2], now[1]
	end
	-- A round of two has only its order to turn: the swap above would undo itself.
	if n == 2 then
		return rows[hour % 2 + 1]
	end
	return rows[now[hour % n + 1]]
end

-- The player's own quest of the board, but a warehouse: a table, or nil.
local function job_of(p)
	local job = p:vars()[HOLD]
	return if type(job) == "table" then job else nil
end

-- Whether the player may take anything of the board: true, or false and why. Reads only.
function M.can_take(p)
	if p.dead then
		return false, W.dead
	end
	if job_of(p) ~= nil or farm.running(p) ~= nil then
		return false, W.already
	end
	local left = p:timer_left(HOLD)
	if left ~= nil then
		return false, say("wait", time_words(left))
	end
	return true
end

-- What a player who is in a closed place now is told; nil: it is in none.
local function inside_words(p)
	local run = farm.run(p)
	return if run == nil then nil elseif run.by ~= nil then W.in_dungeon else W.in_ware
end

local function hold(p)
	if cfg.cooldown > 0 then
		p:timer(HOLD, cfg.cooldown)
	end
end

-- The things asked for against the pay, and the job is over: all of it or nothing
-- (`nvf.exchange`, online-server.md §26.298), so one job is paid once.
local function pay(p, job, on)
	local why = if job.kind == "courier" then "a parcel for " .. job.to else job.kind
	p:exchange({ why = "board: " .. why, take = { { job.item, job.count } }, caps = job.caps, xp = job.xp, clear = { HOLD } }, function(ok, why)
		if on ~= nil then
			on(ok)
		end
		if not ok then
			nvf.warn("board: the job of " .. p.name .. " is not paid: " .. why)
			return
		end
		local line = say("paid", job.name, pay_words(job.caps, job.xp))
		p:notify(line)
		p:tell(line)
		nvf.log(string.format("board: %s finished %s (%d caps, %d XP)", p.name, job.kind, job.caps, job.xp))
	end)
end

-- The places the plugin has (their marker is placed): nil while the server looks.
local function open_places()
	local out = {}
	for _, w in places do
		if type(nvf.world.where(w.enter)) == "table" then
			table.insert(out, w)
		end
	end
	return out
end

-- Courier.

local function round_to(n, step)
	return math.floor(n / step + 0.5) * step
end

-- The order of difficulty `tier` for this player this hour, or nil: an NPC in the tier's
-- range who is there now. Drawn by the character and the hour, so opening the board again
-- draws nothing else.
function M.order(p, tier)
	local near = {}
	for _, to in cfg.recipients do
		local d = nvf.world.way(cfg.terminal, to.ref)
		if type(d) == "number" and d >= (tier.from or 0) and d < (tier.to or math.huge) then
			local at = nvf.world.where(to.ref)
			if type(at) == "table" and at.there then
				table.insert(near, { to = to, way = d, at = at })
			end
		end
	end
	if #near == 0 then
		return nil
	end
	local pick = near[hash(p.character_id .. ":" .. hour_now() .. ":" .. tier.id) % #near + 1]
	local km = pick.way / cfg.units_per_km
	return {
		kind = "courier",
		to = pick.to.ref,
		to_name = words(pick.to, "name") or pick.at.name,
		place = words(pick.to, "place") or pick.at.cell_name,
		km = km,
		limit = math.ceil((tier.grace + pick.way / tier.pace) / 60) * 60,
		caps = round_to(tier.caps + km * tier.caps_km, 5),
		xp = round_to(tier.xp + km * tier.xp_km, 5),
		-- The parcel is the warehouses' plugin's own item; without that plugin, a plain one.
		item = if cfg.parcel_else ~= nil and #open_places() == 0 then cfg.parcel_else else cfg.parcel,
		count = 1,
	}
end

local function take_courier(p, tier)
	local ok, why = M.can_take(p)
	if not ok then
		return false, why
	end
	if p.level < tier.level then
		return false, say("need_level", tier.level)
	end
	local job = M.order(p, tier)
	if job == nil then
		return false, say("courier_none", words(tier, "name"))
	end
	job.name = W.courier_title .. ": " .. job.to_name
	job.deadline = nvf.time.real() + job.limit
	p:vars()[HOLD] = job
	hold(p)
	p:give(job.item, 1, "board: a parcel for " .. job.to)
	local line = say("parcel", job.to_name, job.place, time_words(job.limit))
	p:notify(line)
	p:tell(line)
	nvf.log(string.format("board: %s took a parcel for %s, %.1f km, %d s, %d caps", p.name, job.to, job.km, job.limit, job.caps))
	return true
end

-- What the board last saw of a player's job, by character: the count held, the last time
-- told, the refusal told.
local seen = {}

local function take_back(p, job)
	local have = math.min(p:count(job.item) or 0, job.count)
	if have > 0 then
		p:take(job.item, have, "board: the parcel is taken back")
	end
end

local function watch_courier(p, job, was)
	local left = job.deadline - nvf.time.real()
	if left <= 0 then
		take_back(p, job)
		p:vars()[HOLD] = nil
		p:notify(say("parcel_late", job.to_name))
		nvf.log("board: " .. p.name .. " was late with a parcel for " .. job.to)
		return
	end
	if p.dead then
		return
	end
	local have = p:count(job.item) or 0
	if have >= 1 then
		was.had = true
		local at = nvf.world.where(job.to)
		local d = p:distance(job.to)
		if d ~= nil and d <= cfg.reach then
			pay(p, job)
			return
		elseif type(at) == "table" and not at.there and p.cell == at.cell and not was.away then
			was.away = true
			p:notify(say("parcel_away", job.to_name))
		end
	elseif was.had then
		was.had = false
		p:notify(W.parcel_lost)
	end
	for _, mark in { 300, 60 } do
		if left <= mark and (was.told or math.huge) > mark and job.limit > mark then
			was.told = mark
			p:notify(say("parcel_time", time_words(left), job.to_name))
			break
		end
	end
end

-- What is brought: meat, hides, a rare item.

local BRING = { "meat", "hide", "rare" }

local function take_bring(p, kind)
	local ok, why = M.can_take(p)
	if not ok then
		return false, why
	end
	local row = M.row_of(kind, hour_now())
	if row == nil then
		return false, say("empty", W[kind .. "_name"])
	end
	local count = row.count or 1
	local job = { kind = kind, name = W[kind .. "_name"] .. ": " .. words(row, "name"), item = row.item, item_name = words(row, "name"), count = count, caps = row.caps, xp = row.xp }
	p:vars()[HOLD] = job
	hold(p)
	p:notify(say("taken", job.name))
	nvf.log(string.format("board: %s took %s: %d x %s", p.name, kind, count, row.item))
	return true
end

local function watch_bring(p, job, was)
	local n = math.min(p:count(job.item) or 0, job.count)
	local before = was.n
	was.n = n
	if n >= job.count and (before == nil or before < n) then
		p:notify(say("bring_ready", job.name))
	elseif before ~= nil and n > before then
		p:notify(say("progress", job.name, n, job.count))
	end
end

-- `after`, if any, is called once the pay is given or refused, a frame later.
function M.finish(p, after)
	local job = job_of(p)
	if job == nil then
		return false, inside_words(p) or W.nothing
	end
	if p.dead then
		return false, W.dead
	end
	if job.kind == "courier" then
		return false, M.goal(p)
	end
	local have = p:count(job.item) or 0
	if have < job.count then
		return false, say("not_here", say("progress", job.name, have, job.count))
	end
	pay(p, job, function(ok)
		if not ok then
			p:notify(say("not_here", say("progress", job.name, math.min(p:count(job.item) or 0, job.count), job.count)))
		end
		if after ~= nil then
			nvf.after(0, after)
		end
	end)
	return true
end

function M.drop(p)
	local job = job_of(p)
	if job == nil then
		return false, inside_words(p) or W.none
	end
	if job.kind == "courier" then
		take_back(p, job)
	end
	p:vars()[HOLD] = nil
	p:notify(say("dropped", job.name))
	nvf.log("board: " .. p.name .. " gave up " .. job.kind)
	return true
end

-- Warehouses.

local function take_ware(p, kind, tier_no)
	local ok, why = M.can_take(p)
	if not ok then
		return false, why
	end
	local tier = cfg.warehouse.tiers[tier_no]
	if p.level < tier.level then
		return false, say("need_level", tier.level)
	end
	local soonest = nil
	for _, w in open_places() do
		local state, x = farm.state(w.id)
		if state == "free" then
			return farm.take(p, w.id, { tier = tier_no, preset = kind.loot[math.min(tier_no, #kind.loot)] })
		end
		local left = if state == "rest" then x else math.max(1, x.deadline - nvf.time.real())
		soonest = math.min(soonest or left, left)
	end
	if soonest == nil then
		return false, W.ware_none
	end
	return false, say("ware_busy", time_words(soonest))
end

-- The words for what the player has to do now, or nil with no job. `whole`: a parcel's time
-- in whole minutes to the last (the Pip-Boy's list is sent again at each change).
function M.goal(p, whole)
	local job = job_of(p)
	if job == nil then
		return nil
	elseif job.kind == "courier" then
		return say("courier_goal", job.to_name, job.place, time_words(math.max(if whole then 60 else 1, job.deadline - nvf.time.real())))
	end
	local have = math.min(p:count(job.item) or 0, job.count)
	return say("bring_goal", job.count, job.item_name, have, job.count)
end

-- The windows.

local function refused(p, ok, why)
	if ok == false and why ~= nil then
		p:notify(why)
	end
	return ok
end

local function courier_window(p)
	local list = {}
	for _, tier in cfg.courier do
		local name = words(tier, "name")
		if p.level < tier.level then
			table.insert(list, say("locked", tier.level, name))
		else
			local o = M.order(p, tier)
			table.insert(list, if o == nil then say("courier_none", name) else say("courier_line", name, o.to_name, o.place, o.km, time_words(o.limit), say("caps", o.caps)))
		end
	end
	p:window({
		id = "board_courier",
		title = W.courier_title,
		text = W.courier_text,
		list = list,
		buttons = { { id = "take", label = W.take }, { id = "back", label = W.back } },
		on = function(q, button, selected, _input)
			if button == "back" then
				M.open(q)
			elseif button == "take" then
				local tier = selected and cfg.courier[selected]
				if tier == nil then
					q:notify(W.pick)
					courier_window(q)
				elseif not refused(q, take_courier(q, tier)) then
					courier_window(q)
				end
			end
		end,
	})
end

local function ware_tiers_window(p, kind)
	local list = {}
	for _, tier in cfg.warehouse.tiers do
		local name = words(tier, "name")
		if p.level < tier.level then
			table.insert(list, say("locked", tier.level, name))
		else
			table.insert(list, say("ware_line", name, tier.animals.min, tier.animals.max, pay_words(tier.caps, tier.xp)))
		end
	end
	p:window({
		id = "board_ware_tier",
		title = words(kind, "name"),
		text = W.ware_tier_text,
		list = list,
		buttons = { { id = "take", label = W.take }, { id = "back", label = W.back } },
		on = function(q, button, selected, _input)
			if button == "back" then
				M.ware_window(q)
			elseif button == "take" then
				if selected == nil or cfg.warehouse.tiers[selected] == nil then
					q:notify(W.pick)
					ware_tiers_window(q, kind)
				elseif not refused(q, take_ware(q, kind, selected)) then
					ware_tiers_window(q, kind)
				end
			end
		end,
	})
end

function M.ware_window(p)
	local list = {}
	for _, kind in cfg.warehouse.kinds do
		table.insert(list, words(kind, "name"))
	end
	p:window({
		id = "board_ware",
		title = W.ware_title,
		text = W.ware_text,
		list = list,
		buttons = { { id = "choose", label = W.choose }, { id = "back", label = W.back } },
		on = function(q, button, selected, _input)
			if button == "back" then
				M.open(q)
			elseif button == "choose" then
				local kind = selected and cfg.warehouse.kinds[selected]
				if kind == nil then
					q:notify(W.pick)
					M.ware_window(q)
				else
					ware_tiers_window(q, kind)
				end
			end
		end,
	})
end

local function dungeons_window(p)
	dungeon.window(p, {
		board = true,
		also = M.can_take,
		took = function(list)
			for _, m in list do
				hold(m)
			end
		end,
	}, M.open)
end

-- The board's lines: what choosing each does, and its words.
local function lines(p)
	local out = {
		{ words = W.courier, open = courier_window },
		{ words = if #open_places() > 0 then W.ware else W.ware_none, open = if #open_places() > 0 then M.ware_window else nil, why = W.ware_none },
	}
	for _, kind in BRING do
		local row = M.row_of(kind, hour_now())
		if row == nil then
			table.insert(out, { words = say("empty", W[kind .. "_name"]), why = say("empty", W[kind .. "_name"]) })
		else
			table.insert(out, {
				words = say(kind, row.count or 1, words(row, "name"), pay_words(row.caps, row.xp)),
				take = function(q)
					return take_bring(q, kind)
				end,
			})
		end
	end
	if #dungeon.listed() > 0 then
		table.insert(out, { words = dungeon.title, open = dungeons_window })
	end
	return out
end

function M.open(p)
	local rows = lines(p)
	local list = {}
	for _, r in rows do
		table.insert(list, r.words)
	end
	local left = p:timer_left(HOLD)
	local goal = M.goal(p) or inside_words(p)
	local text = if goal ~= nil then say("text_active", goal) elseif left ~= nil then say("text_wait", time_words(left)) else say("text_free", time_words(cfg.cooldown))
	local buttons = { { id = "take", label = W.take }, { id = "finish", label = W.turn_in }, { id = "drop", label = W.drop } }
	local farms = farm.listed(cfg.terminal)
	if #farms > 0 then
		table.insert(buttons, { id = "farms", label = farm.title })
	end
	table.insert(buttons, { id = "close", label = W.close })
	p:window({
		id = "board",
		title = W.title,
		text = text,
		list = list,
		buttons = buttons,
		on = function(q, button, selected, _input)
			if button == "take" then
				local row = selected and rows[selected]
				if row == nil then
					q:notify(W.pick)
				elseif row.why ~= nil and row.open == nil and row.take == nil then
					q:notify(row.why)
				elseif refused(q, M.can_take(q)) then
					if row.open ~= nil then
						row.open(q)
						return
					end
					refused(q, row.take(q))
				end
			elseif button == "finish" then
				-- The board again once it is paid, as after the rest.
				if refused(q, M.finish(q, function()
					M.open(q)
				end)) then
					return
				end
			elseif button == "drop" then
				refused(q, M.drop(q))
			elseif button == "farms" then
				farm.board(q, farms)
				return
			else
				return
			end
			-- The board again, as it stands now: the press closed the window.
			M.open(q)
		end,
	})
end

-- The player's job in its Pip-Boy (`quest.pipboy_part`); a warehouse is farm.luau's to list.
function M.pipboy(p)
	local job = job_of(p)
	if job == nil then
		return {}
	end
	local objectives = {}
	if job.kind == "courier" then
		table.insert(objectives, { text = M.goal(p, true), done = false, at = job.to })
	else
		local ready = (p:count(job.item) or 0) >= job.count
		table.insert(objectives, { text = M.goal(p), done = ready })
		if ready then
			table.insert(objectives, { text = W.bring_back, done = false, at = cfg.terminal })
		end
	end
	return { { id = "board", name = job.name, text = pay_words(job.caps, job.xp), state = "running", objectives = objectives } }
end

local function look()
	-- Looked up before a player asks: the first answer of the server comes a second later.
	for _, to in cfg.recipients do
		nvf.world.way(cfg.terminal, to.ref)
		nvf.world.where(to.ref)
	end
	open_places()
	local here = {}
	for _, p in nvf.players.all() do
		if p.ready and p.character_id ~= nil then
			local job = job_of(p)
			if job ~= nil then
				local was = seen[p.character_id] or {}
				here[p.character_id] = was
				if job.kind == "courier" then
					watch_courier(p, job, was)
				else
					watch_bring(p, job, was)
				end
			end
		end
	end
	seen = here
end

-- Names the server found nothing for, told once in its log.
local function check()
	local lost = {}
	for _, to in cfg.recipients do
		if nvf.world.where(to.ref) == false then
			table.insert(lost, to.ref)
		elseif nvf.world.way(cfg.terminal, to.ref) == false then
			table.insert(lost, to.ref .. " (no way there)")
		end
	end
	if #lost > 0 then
		nvf.warn("board: no such recipients: " .. table.concat(lost, ", "))
	end
	local n = #open_places()
	nvf.log(string.format("board: %d recipients, %d of %d warehouses placed", #cfg.recipients - #lost, n, #places))
end

-- `config` is the files of board/ as one table (main.luau). Call once, before `farm.start()`.
function M.start(config)
	cfg = table.clone(config)
	assert(type(cfg.terminal) == "string" and cfg.terminal ~= "", "board: notice.terminal names the board")
	cfg.cooldown = cfg.cooldown or 3600
	cfg.rotate = math.max(60, cfg.rotate or 3600)
	cfg.reach = cfg.reach or 250
	cfg.units_per_km = cfg.units_per_km or 70000
	cfg.recipients = cfg.recipients or {}
	cfg.courier = cfg.courier or {}
	assert(#cfg.courier == 0 or type(cfg.parcel) == "string", "board: notice.parcel names the courier's item")
	for i, tier in cfg.courier do
		tier.id = i
		assert(tier.pace > 0, "board: a courier's pace is above 0")
	end
	for _, kind in BRING do
		cfg[kind] = cfg[kind] or {}
		for _, row in cfg[kind] do
			assert(type(row.item) == "string" and row.caps and row.xp, "board: a " .. kind .. " row has its item, caps and xp")
		end
	end
	cfg.warehouse = cfg.warehouse or {}
	cfg.warehouse.tiers = cfg.warehouse.tiers or {}
	cfg.warehouse.kinds = cfg.warehouse.kinds or {}
	table.sort(cfg.warehouse.tiers, function(a, b)
		return a.level < b.level
	end)
	for _, tier in cfg.warehouse.tiers do
		assert(type(tier.animals) == "table", "board: a warehouse's tier says how many enemies (animals)")
	end
	for i, w in cfg.warehouse.places or {} do
		local place = { id = w.id or ("ware" .. i), enter = w.enter }
		table.insert(places, place)
		farm.define({
			id = place.id,
			name = words(w, "name"),
			hidden = true,
			words = "ware",
			cell = w.cell,
			world = w.world,
			enter = w.enter,
			exit = w.exit,
			spawns = w.spawns,
			loot = w.loot,
			doors = w.doors,
			tiers = cfg.warehouse.tiers,
			limit = cfg.warehouse.limit,
			rest = cfg.warehouse.rest,
			party = cfg.warehouse.party,
			offline = cfg.warehouse.offline,
			cooldown = 0,
			pay_now = true,
			guard = M.can_take,
			on_take = hold,
			on_void = function(p)
				p:timer(HOLD, nil)
			end,
		})
	end
	nvf.world.terminal(cfg.terminal)
	nvf.on("activate", function(p, reference)
		if string.lower(reference) == string.lower(cfg.terminal) then
			M.open(p)
		end
	end)
	farm.share(cfg.terminal)
	table.insert(dungeon.on_free, function(p)
		p:timer(HOLD, nil)
	end)
	quest.pipboy_part(M.pipboy)
	nvf.every(1, look)
	nvf.after(10, check)
	-- For admins: end a player's wait (and its job), or read it.
	nvf.command("board", { admin = true, help = W.admin_help }, function(p, args, _line)
		local on = if args[2] then nvf.players.get(args[2]) else p
		local back = function(text)
			if p then
				p:tell(text)
			else
				nvf.log(text)
			end
		end
		if on == nil or (args[1] ~= "free" and args[1] ~= "show") then
			back(W.admin_help)
			return
		end
		if args[1] == "free" then
			if job_of(on) ~= nil then
				M.drop(on)
			end
			on:timer(HOLD, nil)
		end
		local left = on:timer_left(HOLD)
		back(on.name .. ": " .. (M.goal(on) or "-") .. "; " .. (if left then time_words(left) else "0"))
	end)
end

return M
