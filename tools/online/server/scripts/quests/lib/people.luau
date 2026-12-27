--!nonstrict
-- The NPCs made in the quest editor (npcs/<key>.toml with a `body`; online-server.md
-- §26.269): each is put at its point as the server starts, moved when the point is, and back
-- some time after its death. How they look is in the editor's plugin; their level, health,
-- route and whether their things can be taken are told to the server here (§26.280), so
-- those need no restart.

local P = {}

-- key -> { npc, where, wait, name, manner }.
local wanted = {}
-- What this run of the package did with each: { sign, id (its spawn), refused, died }.
local put = {}
local fresh = false

local function tag_of(key)
	return "npc:" .. key
end
P.tag_of = tag_of

-- A row of npcs/ with a body, and the points there are.
function P.define(key, row, points, name)
	local body = row.body
	if (body.point or "") == "" then
		return
	end
	local at = points[body.point]
	if at == nil then
		nvf.warn(string.format("the NPC %s stands nowhere: there is no point %s", key, body.point))
		return
	end
	local function spot(p)
		return { cell = p.cell, x = p.x, y = p.y, z = p.z, yaw = p.yaw or 0 }
	end
	local route = {}
	for _, id in body.route or {} do
		if points[id] then
			table.insert(route, spot(points[id]))
		else
			nvf.warn(string.format("the NPC %s: there is no point %s of its route", key, id))
		end
	end
	if #route > 0 then
		table.insert(route, 1, spot(at))
	end
	local function set(n)
		return if (n or 0) > 0 then n else nil
	end
	wanted[key] = {
		manner = {
			level = set(body.level),
			health = set(body.health),
			keeps = not body.loot,
			route = route,
			wait = body.wait or 0,
		},
		npc = row.npc,
		name = name or key,
		where = spot(at),
		-- One that cannot be killed is missing only when something took it away.
		wait = if body.mortal then body.respawn or 600 else 5,
	}
end

local function sign_of(w)
	local a = w.where
	return string.format("%s %s %.0f %.0f %.0f %.0f", w.npc, a.cell, a.x, a.y, a.z, a.yaw)
end

local function place(key, w)
	nvf.world.despawn(tag_of(key))
	local sign = sign_of(w)
	put[key] = { sign = sign, id = nvf.world.spawn(w.npc, 1, w.where, tag_of(key)) }
	nvf.world.manner(tag_of(key), w.manner)
	nvf.store.set("npc." .. key, sign)
end

local function look()
	local now = nvf.time.uptime()
	for key, w in wanted do
		local at = put[key]
		local alive = nvf.world.alive(tag_of(key))
		if at == nil then
			-- Read again while the server runs: who stands where it should stays there.
			local sign = nvf.store.get("npc." .. key)
			if fresh or alive == nil or sign ~= sign_of(w) then
				place(key, w)
			else
				put[key] = { sign = sign }
				nvf.world.manner(tag_of(key), w.manner)
			end
		elseif at.refused or alive == nil then
			-- Not of the plugin the server runs, or not counted yet.
			continue
		elseif alive > 0 then
			at.died = nil
		elseif at.died == nil then
			at.died = now
		elseif now - at.died >= w.wait then
			place(key, w)
		end
	end
	fresh = false
end

-- The body of one that is no more in the files goes.
local function clear()
	for _, k in nvf.store.keys("npc.") do
		local key = string.sub(k, 5)
		if wanted[key] == nil then
			nvf.world.despawn(tag_of(key))
			nvf.store.set(k, nil)
		end
	end
end

function P.run()
	-- The plugin may be another one after a start: each is made anew.
	nvf.on("server_start", function()
		fresh = true
	end)
	nvf.on("action_done", function(id, ok, why)
		for key, at in put do
			if at.id == id and not ok then
				at.refused = true
				nvf.warn(string.format("%s (%s) is not put in the world: %s. A new NPC is there after the server's next restart", wanted[key].name, wanted[key].npc, tostring(why)))
			end
		end
	end)
	local cleared = false
	nvf.every(1, function()
		if not cleared then
			cleared = true
			clear()
		end
		look()
	end)
end

return P
