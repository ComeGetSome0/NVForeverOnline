--!nonstrict
-- The containers put into the world in the quest editor (chests/<id>.toml; online-server.md
-- §26.295): each stands at its point, filled by its loot preset, and the server fills it
-- anew some time after it was opened (`nvf.world.stock`). They are containers of the game's
-- or of a plugin's, so a new one is there at once, with no restart. One that stands where it
-- should stays there with what is in it, over a reload and a restart.

local C = {}

-- How many are put into the world in a second: a server's first start with hundreds of them
-- goes on meanwhile.
local AT_ONCE = 10
-- Seconds one taken away by something else is missed before it is put back.
local MISSED = 5

-- id -> { base, name, where, loot, refill }.
local wanted = {}
-- What this run of the package did with each: { id (its spawn), stock, refused, gone }.
local put = {}

local function tag_of(id)
	return "chest:" .. id
end
C.tag_of = tag_of

-- A row of chests/, and the points there are.
function C.define(id, row, points)
	if (row.point or "") == "" then
		return
	end
	local at = points[row.point]
	if at == nil then
		nvf.warn(string.format("the container %s stands nowhere: there is no point %s", id, row.point))
		return
	end
	local base = (row.like or {}).edid or ""
	if base == "" then
		nvf.warn(string.format("the container %s is left out: it does not say which container it is", id))
		return
	end
	wanted[id] = {
		base = base,
		name = if (row.name or "") ~= "" then row.name else id,
		where = { cell = at.cell, x = at.x, y = at.y, z = at.z, yaw = at.yaw or 0, lean_x = at.lean_x or 0, lean_y = at.lean_y or 0 },
		loot = row.loot or "",
		refill = row.refill or 60,
	}
end

local function sign_of(w)
	local a = w.where
	local sign = string.format("%s %s %.0f %.0f %.0f %.0f", w.base, a.cell, a.x, a.y, a.z, a.yaw)
	-- One that stands upright has the sign it always had, and so stays with what is in it.
	if a.lean_x == 0 and a.lean_y == 0 then
		return sign
	end
	return string.format("%s %.0f %.0f", sign, a.lean_x, a.lean_y)
end

local function place(id, w)
	nvf.world.despawn(tag_of(id))
	put[id] = { id = nvf.world.spawn(w.base, 1, w.where, tag_of(id)) }
	if w.loot ~= "" then
		nvf.world.stock(tag_of(id), w.loot, w.refill, true)
	end
	nvf.store.set("chest." .. id, { sign = sign_of(w), loot = w.loot })
end

local function look()
	local now = nvf.time.uptime()
	local left = AT_ONCE
	for id, w in wanted do
		local at = put[id]
		local alive = nvf.world.alive(tag_of(id))
		local missing = false
		if at == nil then
			-- Read again, or the server started: one that is where it should be stays, and
			-- another preset fills it at once. With none it has what the game puts in it.
			local kept = nvf.store.get("chest." .. id)
			if alive == nil or type(kept) ~= "table" or kept.sign ~= sign_of(w) or (w.loot == "" and kept.loot ~= "") then
				missing = true
			else
				put[id] = {}
				if w.loot ~= "" then
					put[id].stock = nvf.world.stock(tag_of(id), w.loot, w.refill, kept.loot ~= w.loot)
				end
				if kept.loot ~= w.loot then
					nvf.store.set("chest." .. id, { sign = kept.sign, loot = w.loot })
				end
			end
		elseif at.lost then
			missing = true
		elseif at.refused or alive == nil then
			-- Not of the plugins the server runs, or not counted yet.
			continue
		elseif alive > 0 then
			at.gone = nil
		elseif at.gone == nil then
			at.gone = now
		else
			missing = now - at.gone >= MISSED
		end
		if missing and left > 0 then
			left -= 1
			place(id, w)
		end
	end
end

-- One that is no more in the files goes, with what is in it.
local function clear()
	for _, k in nvf.store.keys("chest.") do
		local id = string.sub(k, 7)
		if wanted[id] == nil then
			nvf.world.despawn(tag_of(id))
			nvf.store.set(k, nil)
		end
	end
end

function C.run()
	nvf.on("action_done", function(done, ok, why)
		if ok then
			return
		end
		for id, at in put do
			if at.id == done then
				at.refused = true
				nvf.warn(string.format("the container %s (%s) is not put in the world: %s", wanted[id].name, wanted[id].base, tostring(why)))
			elseif at.stock == done then
				-- Nothing of its tag stands there any more.
				at.lost = true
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

return C
