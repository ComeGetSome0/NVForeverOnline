--!nonstrict
-- The PvP arena (tools/online/server/scripts/README.md, online-server.md §26.158).
--
-- A terminal of the arena (its Editor ID in package.toml's `terminal`; `/arena` inside the
-- arena does the same) puts a player in a queue: 1x1, 2x2 or 3x3. Once a queue holds its
-- players a match starts: each fighter picks a kit (energy weapons, unarmed, melee, guns)
-- in a window, then the two teams are moved to their ends of the arena with that kit, at
-- full health. A fighter who dies comes back at once on the stands, keeping what it carried
-- (no body: a respawn rule, `p:respawn_rule`). The last team standing wins (caps for each
-- of its fighters); then the kits are taken back and everyone is on the stands.
--
-- Players hurt one another inside the arena only as opponents of a running match
-- (spectators on the stands cannot be hurt); outside it the server's own PvP rules stand
-- (`pvp_elsewhere = false` refuses every hit outside). Needs pvp = 'on' in server.toml.

local cfg = nvf.config
local cell: string = cfg.cell or ""
local open = nvf.store.get("open") ~= false

local MODES = {
	{ id = "1x1", size = 1 },
	{ id = "2x2", size = 2 },
	{ id = "3x3", size = 3 },
}

-- Words (`lang` in package.toml: "en" or "ru").
local WORDS = {
	en = {
		title = "Arena",
		menu_text = "Pick a fight and join its queue. When it is full, the match starts.",
		queue_row = "%s: %d of %d waiting%s",
		you_in = " (you are in it)",
		join = "Join",
		leave = "Leave the queue",
		best = "The best",
		close = "Close",
		closed = "The arena is closed",
		pick_row = "Pick a line first",
		joined = "You are in the %s queue (%d of %d). You will be moved to the arena when the match starts.",
		left = "You left the %s queue",
		not_queued = "You are in no queue",
		busy = "You are in a match already",
		dead = "Come back to life first",
		inside_only = "Use the arena's terminal (or /arena inside the arena)",
		kit_title = "Arena: your kit",
		kit_text = "Pick your kit for the %s match. In %d s the match starts with the kit picked (else: %s).",
		take = "Take",
		kit_taken = "Your kit: %s",
		match_starts = "Arena %s: %s against %s. Pick your kits!",
		fight = "Fight!",
		get_ready = "The match starts in %d s",
		out = "%s is out",
		out_by = "%s was beaten by %s",
		won = "Arena %s: %s won (%d caps each)",
		draw = "Arena %s: a draw (time is up)",
		dropped = "%s left: the %s match goes on without them",
		cancelled = "Arena: the match was called off (%s)",
		no_hit = "Here only the fighters of a match hurt one another",
		only_arena = "Players fight only in the arena",
		top_title = "Arena: the best",
		top_row = "%d. %s: %d wins",
		nobody = "Nobody has won yet",
		opened = "The arena is open",
		shut = "The arena is closed",
		admin_only = "Only an admin does that",
		help = "arena (the queues) | leave | top (admins: open | close | stop)",
		team_a = "Team A",
		team_b = "Team B",
		names_and = ", ",
	},
	ru = {
		title = "Арена",
		menu_text = "Выбери бой и встань в очередь. Когда она наберётся, матч начнётся.",
		queue_row = "%s: ждут %d из %d%s",
		you_in = " (ты в очереди)",
		join = "Встать в очередь",
		leave = "Выйти из очереди",
		best = "Лучшие",
		close = "Закрыть",
		closed = "Арена закрыта",
		pick_row = "Сначала выбери строку",
		joined = "Ты в очереди %s (%d из %d). Когда матч начнётся, тебя перенесёт на арену.",
		left = "Ты вышел из очереди %s",
		not_queued = "Ты не стоишь в очереди",
		busy = "Ты уже в матче",
		dead = "Сначала оживи",
		inside_only = "Подойди к терминалу арены (или /arena на арене)",
		kit_title = "Арена: снаряжение",
		kit_text = "Выбери снаряжение на матч %s. Через %d с матч начнётся с выбранным (иначе: %s).",
		take = "Взять",
		kit_taken = "Твоё снаряжение: %s",
		match_starts = "Арена %s: %s против %s. Выбирайте снаряжение!",
		fight = "В бой!",
		get_ready = "Матч начнётся через %d с",
		out = "%s выбывает",
		out_by = "%s побеждён игроком %s",
		won = "Арена %s: победа — %s (по %d крышек)",
		draw = "Арена %s: ничья (время вышло)",
		dropped = "%s ушёл: матч %s продолжается без него",
		cancelled = "Арена: матч отменён (%s)",
		no_hit = "Здесь бьют друг друга только бойцы матча",
		only_arena = "Игроки сражаются только на арене",
		top_title = "Арена: лучшие",
		top_row = "%d. %s: побед %d",
		nobody = "Пока никто не побеждал",
		opened = "Арена открыта",
		shut = "Арена закрыта",
		admin_only = "Это может только админ",
		help = "arena (очереди) | leave | top (админы: open | close | stop)",
		team_a = "Команда A",
		team_b = "Команда B",
		names_and = ", ",
	},
}
local W = WORDS[cfg.lang or "en"] or WORDS.en

local function say(key: string, ...): string
	return string.format(W[key] or key, ...)
end

-- Places of the arena's cell: config's lists, each a reference's Editor ID or {x, y, z, yaw}.
local function place(v)
	if type(v) == "table" then
		return { cell = cell, x = v.x, y = v.y, z = v.z, yaw = v.yaw or 0 }
	end
	return v
end
local function places(list)
	local out = {}
	for _, v in list or {} do
		table.insert(out, place(v))
	end
	return out
end
local STANDS = places(cfg.stands)
local TEAM_SPOTS = { places(cfg.team_a), places(cfg.team_b) }

-- The kits, in the window's order (package.toml's [config.presets.*] and `kits`).
local KITS = {}
for _, id in cfg.kits or {} do
	local k = (cfg.presets or {})[id]
	if k ~= nil then
		local ru = cfg.lang == "ru"
		table.insert(KITS, { id = id, name = (ru and k.name_ru) or k.name or id, about = (ru and k.about_ru) or k.about, items = k.items or {} })
	end
end
local DEFAULT_KIT = cfg.default_kit or (KITS[1] and KITS[1].id) or ""
local function kit(id: string)
	for _, k in KITS do
		if k.id == id then
			return k
		end
	end
	return nil
end

local function inside(p): boolean
	return cell ~= "" and p ~= nil and p.valid and string.lower(p.cell or "") == string.lower(cell)
end

-- The queues: mode id -> characters, in the order they joined.
local queues: { [string]: { string } } = { ["1x1"] = {}, ["2x2"] = {}, ["3x3"] = {} }
-- The match running: mode, teams (characters), who still stands, kits picked, phase
-- ("kits", "fight", "end"), its timers.
local match = nil
-- Defined below (they call one another).
local fight, start_next

-- Who hurt whom last (victim's character -> attacker's name, time).
local last_hit: { [string]: { by: string, at: number } } = {}

local function queued_in(ch: string): string?
	for id, q in queues do
		if table.find(q, ch) then
			return id
		end
	end
	return nil
end

local function team_of(ch: string): number?
	if match == nil then
		return nil
	end
	for t = 1, 2 do
		if table.find(match.teams[t], ch) then
			return t
		end
	end
	return nil
end

local function names(list: { string }): string
	local out = {}
	for _, ch in list do
		local p = nvf.players.by_character(ch)
		table.insert(out, if p then p.name else (match and match.names[ch]) or ch)
	end
	return table.concat(out, W.names_and)
end

local function fighters(): { string }
	local all = {}
	if match ~= nil then
		for t = 1, 2 do
			for _, ch in match.teams[t] do
				table.insert(all, ch)
			end
		end
	end
	return all
end

-- What a kit gave a character, owed back (kept in the store: a fighter who leaves or a
-- restart still gives it back at its next log-in).
local function owe(ch: string, items)
	nvf.store.set("owe:" .. ch, items)
end

-- Take back what `p` owes (no more than it holds), and its rule.
local function settle(p)
	local key = "owe:" .. p.character_id
	local items = nvf.store.get(key)
	p:respawn_rule(nil)
	if type(items) ~= "table" then
		return
	end
	for item, n in items do
		local have = p:count(item) or 0
		local back = math.min(have, n)
		if back > 0 then
			p:take(item, back, "arena kit back")
		end
	end
	nvf.store.set(key, nil)
end

local function stands_place()
	return STANDS[math.random(1, math.max(#STANDS, 1))]
end

-- Each fighter on the stands, its kit back; the match over (the next one may start).
local function finish_after()
	for _, ch in fighters() do
		local p = nvf.players.by_character(ch)
		if p ~= nil then
			settle(p)
			p:heal()
			if not p.dead and #STANDS > 0 then
				p:teleport(stands_place())
			end
		end
	end
	match = nil
	nvf.after(1, function()
		start_next()
	end)
end

local function finish(winner: number?, why: string)
	if match == nil or match.phase == "end" then
		return
	end
	match.phase = "end"
	if match.timer then
		nvf.cancel(match.timer)
	end
	local mode = match.mode
	if winner ~= nil then
		local prize = cfg.prize or 0
		for _, ch in match.teams[winner] do
			local key = "wins:" .. ch
			nvf.store.set(key, (nvf.store.get(key) or 0) + 1)
			nvf.store.set("name:" .. ch, match.names[ch] or ch)
			local p = nvf.players.by_character(ch)
			if p ~= nil and prize > 0 then
				p:give("Caps001", prize, "arena win")
			end
		end
		nvf.chat.broadcast(say("won", mode, names(match.teams[winner]), cfg.prize or 0), W.title)
	elseif why == "draw" then
		nvf.chat.broadcast(say("draw", mode), W.title)
	else
		nvf.chat.broadcast(say("cancelled", why), W.title)
	end
	nvf.after(cfg.end_seconds or 4, finish_after)
end

-- A team with nobody standing loses (both: a draw).
local function check_teams()
	if match == nil or match.phase ~= "fight" then
		return
	end
	local standing = { 0, 0 }
	for t = 1, 2 do
		for _, ch in match.teams[t] do
			if match.alive[ch] then
				standing[t] += 1
			end
		end
	end
	if standing[1] == 0 and standing[2] == 0 then
		finish(nil, "draw")
	elseif standing[1] == 0 then
		finish(2, "")
	elseif standing[2] == 0 then
		finish(1, "")
	end
end

local function out(ch: string, by: string?)
	if match == nil or not match.alive[ch] then
		return
	end
	match.alive[ch] = nil
	local name = match.names[ch] or ch
	if by ~= nil then
		nvf.chat.broadcast(say("out_by", name, by), W.title)
	else
		nvf.chat.broadcast(say("out", name), W.title)
	end
	check_teams()
end

local function kit_line(k): string
	if k.about ~= nil then
		return `{k.name}: {k.about}`
	end
	local parts = {}
	for _, it in k.items do
		table.insert(parts, if (it.count or 1) > 1 then `{it.item} x{it.count}` else it.item)
	end
	return `{k.name}: {table.concat(parts, ", ")}`
end

local function show_kits(p)
	local list = {}
	for _, k in KITS do
		table.insert(list, kit_line(k))
	end
	local default = kit(DEFAULT_KIT)
	p:window({
		id = "arena-kit",
		title = W.kit_title,
		text = say("kit_text", match.mode, cfg.kit_seconds or 20, default and default.name or "-"),
		list = list,
		buttons = { { id = "take", label = W.take }, { id = "close", label = W.close } },
		on = function(q, button, selected, _input)
			if match == nil or match.phase ~= "kits" or team_of(q.character_id) == nil then
				return
			end
			local k = selected and KITS[selected]
			if button == "take" and k ~= nil then
				match.kits[q.character_id] = k.id
				q:notify(say("kit_taken", k.name))
			end
			-- Everyone picked: no need to wait.
			for _, ch in fighters() do
				if match.kits[ch] == nil then
					return
				end
			end
			fight()
		end,
	})
end

-- The kits' time is over (or all picked): teams to their ends with their kits.
fight = function()
	if match == nil or match.phase ~= "kits" then
		return
	end
	match.phase = "fight"
	if match.timer then
		nvf.cancel(match.timer)
	end
	for t = 1, 2 do
		for i, ch in match.teams[t] do
			local p = nvf.players.by_character(ch)
			if p == nil then
				continue
			end
			p:close_window("arena-kit")
			local k = kit(match.kits[ch] or DEFAULT_KIT)
			local given = {}
			if k ~= nil then
				for _, it in k.items do
					local n = it.count or 1
					p:give(it.item, n, "arena kit")
					given[it.item] = (given[it.item] or 0) + n
					-- Put on at once (its weapon, its armour): the player's game does it
					-- once the item has come.
					if it.equip then
						p:equip(it.item)
					end
				end
			end
			owe(ch, given)
			if #STANDS > 0 then
				p:respawn_rule({ at = STANDS, wait = cfg.respawn_seconds or 3, keep = true })
			end
			p:heal()
			local spots = TEAM_SPOTS[t]
			if #spots > 0 then
				p:teleport(spots[((i - 1) % #spots) + 1])
			end
			match.alive[ch] = true
			p:notify(say("get_ready", cfg.ready_seconds or 5))
		end
	end
	-- Hits count once everyone is in place.
	match.armed = false
	nvf.after(cfg.ready_seconds or 5, function()
		if match == nil or match.phase ~= "fight" then
			return
		end
		match.armed = true
		for _, ch in fighters() do
			local p = nvf.players.by_character(ch)
			if p ~= nil then
				p:notify(W.fight)
			end
		end
		match.timer = nvf.after(cfg.match_seconds or 300, function()
			if match == nil or match.phase ~= "fight" then
				return
			end
			-- Time is up: the team with more standing wins, else a draw.
			local standing = { 0, 0 }
			for t = 1, 2 do
				for _, ch in match.teams[t] do
					if match.alive[ch] then
						standing[t] += 1
					end
				end
			end
			if standing[1] > standing[2] then
				finish(1, "")
			elseif standing[2] > standing[1] then
				finish(2, "")
			else
				finish(nil, "draw")
			end
		end)
	end)
	-- One who left while picking counts as out.
	check_teams()
end

-- A full queue starts its match (one match at a time); its players who left or are dead
-- are passed over.
start_next = function()
	if match ~= nil or not open then
		return
	end
	for _, m in MODES do
		local q = queues[m.id]
		local ready = {}
		for _, ch in q do
			local p = nvf.players.by_character(ch)
			if p ~= nil and p.ready and not p.dead then
				table.insert(ready, ch)
			end
			if #ready == m.size * 2 then
				break
			end
		end
		if #ready == m.size * 2 then
			for _, ch in ready do
				table.remove(q, table.find(q, ch))
			end
			-- Teams in turn of joining: 1st, 3rd, 5th against 2nd, 4th, 6th.
			local teams = { {}, {} }
			local names_of = {}
			for i, ch in ready do
				table.insert(teams[((i - 1) % 2) + 1], ch)
				local p = nvf.players.by_character(ch)
				names_of[ch] = p and p.name or ch
			end
			match = { mode = m.id, teams = teams, names = names_of, alive = {}, kits = {}, phase = "kits", armed = false }
			nvf.chat.broadcast(say("match_starts", m.id, names(teams[1]), names(teams[2])), W.title)
			for _, ch in ready do
				local p = nvf.players.by_character(ch)
				if p ~= nil then
					show_kits(p)
				end
			end
			match.timer = nvf.after(cfg.kit_seconds or 20, fight)
			return
		end
	end
end

local function join(p, mode: string)
	local m = nil
	for _, x in MODES do
		if x.id == mode then
			m = x
		end
	end
	if m == nil then
		return
	end
	if not open then
		p:notify(W.closed)
		return
	end
	if team_of(p.character_id) ~= nil then
		p:notify(W.busy)
		return
	end
	if p.dead then
		p:notify(W.dead)
		return
	end
	local was = queued_in(p.character_id)
	if was ~= nil then
		table.remove(queues[was], table.find(queues[was], p.character_id))
	end
	table.insert(queues[mode], p.character_id)
	p:notify(say("joined", mode, #queues[mode], m.size * 2))
	start_next()
end

local function leave(p)
	local was = queued_in(p.character_id)
	if was == nil then
		p:notify(W.not_queued)
		return
	end
	table.remove(queues[was], table.find(queues[was], p.character_id))
	p:notify(say("left", was))
end

local function top(): { string }
	local rows = {}
	for _, key in nvf.store.keys("wins:") do
		local id = string.sub(key, 6)
		table.insert(rows, { name = nvf.store.get("name:" .. id) or id, wins = nvf.store.get(key) or 0 })
	end
	table.sort(rows, function(a, b)
		return a.wins > b.wins
	end)
	local out = {}
	for i, r in rows do
		if i > 20 then
			break
		end
		table.insert(out, say("top_row", i, r.name, r.wins))
	end
	if #out == 0 then
		table.insert(out, W.nobody)
	end
	return out
end

local function show_top(p)
	p:window({ id = "arena-top", title = W.top_title, list = top(), buttons = { { id = "close", label = W.close } } })
end

-- The terminal's menu: the queues, join or leave.
local function menu(p)
	if not open then
		p:notify(W.closed)
		return
	end
	local mine = queued_in(p.character_id)
	local list = {}
	for _, m in MODES do
		table.insert(list, say("queue_row", m.id, #queues[m.id], m.size * 2, if mine == m.id then W.you_in else ""))
	end
	p:window({
		id = "arena-menu",
		title = W.title,
		text = W.menu_text,
		list = list,
		buttons = { { id = "join", label = W.join }, { id = "leave", label = W.leave }, { id = "top", label = W.best }, { id = "close", label = W.close } },
		on = function(q, button, selected, _input)
			if button == "join" then
				local m = selected and MODES[selected]
				if m == nil then
					q:notify(W.pick_row)
				else
					join(q, m.id)
				end
			elseif button == "leave" then
				leave(q)
			elseif button == "top" then
				show_top(q)
			end
		end,
	})
end

if cfg.terminal ~= nil and cfg.terminal ~= "" then
	nvf.world.terminal(cfg.terminal)
end

nvf.on("activate", function(p, _reference)
	menu(p)
end)

nvf.hook("can_damage", function(a, v)
	if not inside(a) and not inside(v) then
		if cfg.pvp_elsewhere == false then
			return false, W.only_arena
		end
		return nil
	end
	if match ~= nil and match.phase == "fight" and match.armed then
		local ta, tv = team_of(a.character_id), team_of(v.character_id)
		if ta ~= nil and tv ~= nil and ta ~= tv and match.alive[a.character_id] and match.alive[v.character_id] then
			return true
		end
	end
	return false, W.no_hit
end)

nvf.hook("damage", function(a, v, amount)
	if team_of(v.character_id) ~= nil then
		last_hit[v.character_id] = { by = a.name, at = nvf.time.uptime() }
		return amount * (cfg.damage or 1)
	end
	return nil
end)

nvf.on("death", function(p, _killer)
	local ch = p.character_id
	local h = last_hit[ch]
	last_hit[ch] = nil
	if team_of(ch) == nil then
		return
	end
	local by = if h ~= nil and nvf.time.uptime() - h.at <= 30 then h.by else nil
	out(ch, by)
end)

nvf.on("player_leave", function(p, _why)
	local ch = p.character_id
	local was = queued_in(ch)
	if was ~= nil then
		table.remove(queues[was], table.find(queues[was], ch))
	end
	if team_of(ch) ~= nil and match.alive[ch] then
		nvf.chat.broadcast(say("dropped", p.name, match.mode), W.title)
		match.alive[ch] = nil
		check_teams()
	end
end)

-- What a fighter who left (or was on before a restart or a reload) owes comes back.
nvf.on("player_ready", function(p)
	if team_of(p.character_id) == nil and nvf.store.get("owe:" .. p.character_id) ~= nil then
		settle(p)
	end
end)
nvf.after(1, function()
	for _, p in nvf.players.all() do
		if nvf.store.get("owe:" .. p.character_id) ~= nil then
			settle(p)
		end
	end
end)

nvf.command("arena", { help = W.help }, function(p, args, _line)
	local word = string.lower(args[1] or "")
	if word == "open" or word == "close" or word == "stop" then
		if p ~= nil and not p.is_admin then
			p:notify(W.admin_only)
			return
		end
		if word == "stop" then
			if match ~= nil then
				finish(nil, "admin")
			end
			return
		end
		open = word == "open"
		nvf.store.set("open", open)
		if not open then
			queues = { ["1x1"] = {}, ["2x2"] = {}, ["3x3"] = {} }
			if match ~= nil then
				finish(nil, W.shut)
			end
		end
		nvf.chat.broadcast(if open then W.opened else W.shut, W.title)
		return
	end
	if p == nil then
		for _, l in top() do
			nvf.log(l)
		end
		return
	end
	if word == "top" then
		show_top(p)
	elseif word == "leave" then
		leave(p)
	elseif inside(p) or p.is_admin then
		menu(p)
	else
		p:notify(W.inside_only)
	end
end)
