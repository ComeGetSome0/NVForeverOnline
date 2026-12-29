--!nonstrict
-- A bounty on a player's head (tools/online/server/scripts/README.md, online-server.md
-- §26.298): the first feature made of the server's Lua API alone.
--
-- `/bounty` opens the list of the heads that have a price; `/bounty <player> <caps>` puts
-- caps on one, here or away. The caps leave the player and the bounty is written in one
-- exchange, so neither is ever there without the other. A player killed by another has its
-- bounty paid to the killer's bank account, in one exchange too: once, and also to a killer
-- who has just left. One that nobody earned in `days` goes back to those who put it.

local cfg = nvf.config
local LEAST: number = math.max(1, cfg.least or 100)
local MOST: number = math.max(LEAST, cfg.most or 50000)
local FEE: number = math.clamp(cfg.fee or 0, 0, 100)
local LASTS: number = math.max(0, cfg.days or 7) * 86400
local CAPS = "Caps001"
local KEY = "head:"
-- The most who put caps on one head: a bounty that goes back is one exchange of them all.
local BACKERS = 20

-- What the store keeps of a head: `{ name =, total =, till = real seconds, by = { { id =,
-- name =, caps = } } }`, under the character's number.

local WORDS = {
	en = {
		title = "Bounties",
		text = "Caps for whoever kills them. Put yours on a player here, or with /bounty <player> <caps>.",
		row = "%s: %d caps (%s)",
		here = "on the server",
		away = "away",
		nobody = "Nobody's head has a price",
		place = "Put a price",
		close = "Close",
		back = "Back",
		place_text = "Pick a player and type the caps: %d at least, %d%% of them are the server's.",
		caps_hint = "caps",
		no_others = "There is nobody else on the server. A player who is away: /bounty <player> <caps>",
		pick = "Pick a player first",
		amount = "Type a whole number of caps, %d at least",
		unknown = "No player named %s",
		yourself = "Not on your own head",
		full = "At most %d caps may lie on one head: %d more now",
		backers = "Too many players put caps on this head already",
		poor = "You have too few caps: %d are needed",
		refused = "Not done, your caps are with you: try again",
		placed = "You put %d caps on %s (%d of them the server's). On that head now: %d",
		placed_all = "%s put %d caps on the head of %s: now %d",
		placed_quiet = "Somebody put %d caps on the head of %s: now %d",
		you = "There is a price on your head: %d caps",
		paid = "%d caps for the head of %s: on your bank account",
		paid_hand = "%d caps for the head of %s",
		paid_all = "%s earned the bounty on %s: %d caps",
		friends = "No bounty for one of your own",
		returned = "The bounty on %s ran out: %d caps are yours again",
		returned_note = "%d caps back from the bounty on %s",
		admin_only = "Only an admin does that",
		cleared = "The bounty on %s is taken off, the caps go back",
		none = "There is no price on that head",
		help = "bounty (the list) | bounty <player> <caps> (admins: bounty clear <player>)",
	},
	ru = {
		title = "Награды за голову",
		text = "Крышки тому, кто убьёт. Назначить награду можно здесь или так: /bounty <игрок> <крышки>.",
		row = "%s: %d крышек (%s)",
		here = "на сервере",
		away = "не в игре",
		nobody = "Ни за чью голову награды нет",
		place = "Назначить",
		close = "Закрыть",
		back = "Назад",
		place_text = "Выбери игрока и напиши, сколько крышек: не меньше %d, из них %d%% забирает сервер.",
		caps_hint = "крышки",
		no_others = "Других игроков на сервере нет. Если игрок не в игре: /bounty <игрок> <крышки>",
		pick = "Сначала выбери игрока",
		amount = "Напиши целое число крышек, не меньше %d",
		unknown = "Нет игрока с именем %s",
		yourself = "За свою голову нельзя",
		full = "За одну голову не больше %d крышек: сейчас можно добавить %d",
		backers = "За эту голову уже скинулось слишком много игроков",
		poor = "Не хватает крышек: нужно %d",
		refused = "Не вышло, крышки остались у тебя: попробуй ещё раз",
		placed = "Ты назначил %d крышек за голову %s (из них серверу %d). Теперь за неё: %d",
		placed_all = "%s назначает %d крышек за голову %s: теперь %d",
		placed_quiet = "Кто-то назначил %d крышек за голову %s: теперь %d",
		you = "За твою голову назначена награда: %d крышек",
		paid = "%d крышек за голову %s: на твоём счёте в банке",
		paid_hand = "%d крышек за голову %s",
		paid_all = "%s получает награду за голову %s: %d крышек",
		friends = "За своих награды нет",
		returned = "Срок награды за голову %s вышел: %d крышек снова твои",
		returned_note = "%d крышек вернулись: награда за голову %s снята",
		admin_only = "Это может только админ",
		cleared = "Награда за голову %s снята, крышки возвращаются",
		none = "За эту голову награды нет",
		help = "bounty (список) | bounty <игрок> <крышки> (админам: bounty clear <игрок>)",
	},
}
local W = WORDS[cfg.lang] or WORDS.en

local function say(key: string, ...): string
	return string.format(W[key], ...)
end

local function head_of(id: number)
	return nvf.store.get(KEY .. id)
end

-- Every head with a price: its number and what is kept of it, the dearest first.
local function heads()
	local out = {}
	for _, key in nvf.store.keys(KEY) do
		local id, h = tonumber(string.sub(key, #KEY + 1)), nvf.store.get(key)
		if id ~= nil and h ~= nil then
			table.insert(out, { id = id, head = h })
		end
	end
	table.sort(out, function(a, b)
		return a.head.total > b.head.total
	end)
	return out
end

-- Put `caps` of `p`'s on the head of the character `who` (nvf.characters.get's answer).
local function put(p, who, caps: number)
	if who.id == p.id then
		p:notify(W.yourself)
		return
	end
	local fee = math.floor(caps * FEE / 100)
	local head = head_of(who.id) or { name = who.name, total = 0, by = {} }
	if head.total + caps - fee > MOST then
		p:notify(say("full", MOST, math.max(0, MOST - head.total)))
		return
	end
	local mine = nil
	for _, b in head.by do
		if b.id == p.id then
			mine = b
		end
	end
	if mine == nil then
		if #head.by >= BACKERS then
			p:notify(W.backers)
			return
		end
		mine = { id = p.id, name = p.name, caps = 0 }
		table.insert(head.by, mine)
	end
	mine.caps += caps - fee
	head.name = who.name
	head.total += caps - fee
	head.till = nvf.time.real() + LASTS

	-- What it carries first, then its account.
	local carried = math.min(p:count(CAPS) or 0, caps)
	if not cfg.from_bank then
		carried = caps
	end
	if carried < caps and (nvf.bank.balance(p) or 0) < caps - carried or carried > (p:count(CAPS) or 0) then
		p:notify(say("poor", caps))
		return
	end
	p:exchange({
		why = `bounty on {who.name}`,
		take = if carried > 0 then { { CAPS, carried } } else {},
		bank = carried - caps,
		store = { [KEY .. who.id] = head },
	}, function(ok)
		if not ok then
			-- Fewer caps than were counted, or another player's price came in between.
			p:notify(W.refused)
			return
		end
		p:notify(say("placed", caps, who.name, fee, head.total))
		nvf.chat.broadcast(if cfg.anonymous then say("placed_quiet", caps - fee, who.name, head.total) else say("placed_all", p.name, caps - fee, who.name, head.total), W.title)
		if who.player ~= nil then
			who.player:notify(say("you", head.total))
		end
	end)
end

-- The words and the number a player typed: an answer to it when they are no bounty.
local function try_put(p, name: string, typed: string?)
	local caps = tonumber(typed or "")
	if caps == nil or caps ~= math.floor(caps) or caps < LEAST or caps > 1e9 then
		p:notify(say("amount", LEAST))
		return
	end
	local who = nvf.characters.get(name)
	if who == nil then
		p:notify(say("unknown", name))
		return
	end
	put(p, who, caps)
end

-- The caps of `head` back to those who put them.
local function give_back(id: number, head)
	local parts: { any } = { { forget = { KEY .. id } } }
	for _, b in head.by do
		table.insert(parts, { account = b.id, bank = b.caps })
	end
	nvf.exchange(parts, `bounty on {head.name} given back`, function(ok)
		-- As it is now: caps may have been put on it meanwhile, or somebody earned it.
		local now = head_of(id)
		if not ok and now ~= nil then
			-- An account that takes no more: each gets its caps in hand, once it plays.
			nvf.store.set(KEY .. id, nil)
			for _, b in now.by do
				nvf.gift(b.id, { caps = b.caps, note = say("returned_note", b.caps, now.name), why = `bounty on {now.name} given back` })
			end
			return
		end
		if ok then
			for _, b in head.by do
				local who = nvf.characters.get(b.id)
				if who ~= nil and who.player ~= nil then
					who.player:notify(say("returned", head.name, b.caps))
				end
			end
		end
	end)
end

nvf.on("death", function(p, killer)
	if killer == nil or killer.id == nil or killer.id == p.id then
		return
	end
	local head = head_of(p.id)
	if head == nil then
		return
	end
	for _, place in cfg.not_in or {} do
		if place == p.cell or place == p.place then
			return
		end
	end
	local own = not cfg.same_faction and p.faction ~= nil and p.faction == killer.faction
	if own or (not cfg.same_party and p.party ~= nil and p.party == killer.party) then
		killer:notify(W.friends)
		return
	end
	local victim, id = p.name, p.id
	local function paid(total: number, words: string)
		killer:notify(say(words, total, victim))
		nvf.chat.broadcast(say("paid_all", killer.name, victim, total), W.title)
	end
	nvf.exchange({ { account = killer, bank = head.total }, { forget = { KEY .. id } } }, `bounty on {victim}`, function(ok)
		if ok then
			paid(head.total, "paid")
			return
		end
		-- Its account takes no more, or caps were put on the head in the same moment: all that
		-- lies there now, in hand.
		local now = head_of(id)
		if now ~= nil then
			nvf.store.set(KEY .. id, nil)
			nvf.gift(killer, { caps = now.total, why = `bounty on {victim}` })
			paid(now.total, "paid_hand")
		end
	end)
end)

-- The bounties that ran out, looked at once a minute.
nvf.every(60, function()
	if LASTS == 0 then
		return
	end
	local now = nvf.time.real()
	for _, h in heads() do
		if (h.head.till or 0) <= now then
			nvf.log(`the bounty on {h.head.name} ran out`)
			give_back(h.id, h.head)
		end
	end
end)

nvf.on("player_ready", function(p)
	nvf.after(5, function()
		local head = p.valid and p.id ~= nil and head_of(p.id) or nil
		if head ~= nil then
			p:notify(say("you", head.total))
		end
	end)
end)

local menu

local function place_menu(p)
	local names = {}
	for _, o in nvf.players.all() do
		if o.ready and o.id ~= nil and o.id ~= p.id and #names < 64 then
			table.insert(names, o.name)
		end
	end
	p:window({
		id = "place",
		title = W.title,
		text = if #names > 0 then say("place_text", LEAST, FEE) else W.no_others,
		list = names,
		input = if #names > 0 then W.caps_hint else nil,
		buttons = if #names > 0 then { { id = "place", label = W.place }, { id = "back", label = W.back } } else { { id = "back", label = W.back } },
		on = function(who, button, selected, input)
			if button == "back" then
				menu(who)
			elseif button == "place" then
				if selected == nil or names[selected] == nil then
					who:notify(W.pick)
				else
					try_put(who, names[selected], input)
				end
			end
		end,
	})
end

function menu(p)
	local rows = {}
	for _, h in heads() do
		local who = nvf.characters.get(h.id)
		if #rows < 64 then
			table.insert(rows, say("row", h.head.name, h.head.total, if who ~= nil and who.player ~= nil then W.here else W.away))
		end
	end
	p:window({
		id = "main",
		title = W.title,
		text = W.text,
		list = if #rows > 0 then rows else { W.nobody },
		buttons = { { id = "place", label = W.place }, { id = "close", label = W.close } },
		on = function(who, button)
			if button == "place" then
				place_menu(who)
			end
		end,
	})
end

nvf.command("bounty", { help = W.help }, function(p, args, _line)
	local function answer(text: string)
		if p ~= nil then
			p:notify(text)
		else
			nvf.log(text)
		end
	end
	if string.lower(args[1] or "") == "clear" and #args >= 2 then
		if p ~= nil and not p.is_admin then
			answer(W.admin_only)
			return
		end
		local name = table.concat(args, " ", 2)
		local who = nvf.characters.get(name)
		local head = who ~= nil and head_of(who.id) or nil
		if who == nil or head == nil then
			answer(W.none)
			return
		end
		give_back(who.id, head)
		answer(say("cleared", who.name))
		return
	end
	if p == nil then
		for _, h in heads() do
			answer(say("row", h.head.name, h.head.total, `#{h.id}`))
		end
		if #heads() == 0 then
			answer(W.nobody)
		end
		return
	end
	if #args == 0 then
		menu(p)
		return
	end
	-- A name may be of several words: the last one is the caps.
	if #args < 2 then
		answer(say("amount", LEAST))
		return
	end
	try_put(p, table.concat(args, " ", 1, #args - 1), args[#args])
end)
