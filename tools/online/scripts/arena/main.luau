--!strict
-- A PvP arena (tools/online/scripts/README.md): with the server's PvP on, players hurt one
-- another only in the arena's cell; the last to hurt a player who dies there wins the
-- prize; wins are kept in the store; /arena top shows them.

local cfg = nvf.config
local cell: string = cfg.cell or ""
local open = nvf.store.get("open") ~= false

local function inside(p): boolean
	return cell ~= "" and p ~= nil and p.valid and string.lower(p.cell or "") == string.lower(cell)
end

-- Who hurt whom last, inside (victim's character -> attacker's character, time).
local last_hit: { [string]: { by: string, at: number } } = {}

nvf.hook("can_damage", function(a, v)
	if open and inside(a) and inside(v) then
		return true
	end
	return false, "Players fight only in the arena"
end)

nvf.hook("damage", function(a, v, amount)
	last_hit[v.character_id] = { by = a.character_id, at = nvf.time.uptime() }
	return amount * (cfg.damage or 1)
end)

nvf.on("death", function(p, _killer)
	local h = last_hit[p.character_id]
	last_hit[p.character_id] = nil
	if h == nil or nvf.time.uptime() - h.at > 30 or not inside(p) then
		return
	end
	local winner = nvf.players.by_character(h.by)
	if winner == nil then
		return
	end
	local key = "wins:" .. h.by
	local wins = (nvf.store.get(key) or 0) + 1
	nvf.store.set(key, wins)
	nvf.store.set("name:" .. h.by, winner.name)
	if (cfg.prize or 0) > 0 then
		winner:give("Caps001", cfg.prize, "arena win")
	end
	nvf.chat.broadcast(`{winner.name} beat {p.name} in the arena ({wins} wins)`, "Arena")
end)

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
		table.insert(out, `{i}. {r.name}: {r.wins} wins`)
	end
	if #out == 0 then
		table.insert(out, "Nobody has won yet")
	end
	return out
end

nvf.command("arena", { help = "arena join | top (admins: open | close)" }, function(p, args, _line)
	local word = string.lower(args[1] or "top")
	if word == "open" or word == "close" then
		if p ~= nil and not p.is_admin then
			p:notify("Only an admin opens or closes the arena")
			return
		end
		open = word == "open"
		nvf.store.set("open", open)
		nvf.chat.broadcast(if open then "The arena is open" else "The arena is closed", "Arena")
		return
	end
	if p == nil then
		for _, l in top() do
			nvf.log(l)
		end
		return
	end
	if word == "join" then
		if not open then
			p:notify("The arena is closed")
		elseif cfg.marker ~= nil and cfg.marker ~= "" then
			p:teleport(cfg.marker)
		else
			p:notify("The arena is in " .. cell)
		end
	else
		p:window({ id = "arena-top", title = "Arena: the best", list = top(), buttons = { "Close" } })
	end
end)
