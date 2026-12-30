--!nonstrict
-- Quests, farms and the notice board kept by the server (tools/online/server/scripts/
-- README.md, online-server.md §26.205, §26.255). This file only reads what there is and
-- hands it to the modules in lib/: each quest, NPC, item, farm, closed place and container is a
-- file of its own in quests/, npcs/, items/, farms/, places/ and chests/, the notice board's
-- are in board/.
-- Rows of the older layout, all in package.toml, still work beside them.

local quest = require("lib/quest")
local farm = require("lib/farm")
local board = require("lib/board")
local graph = require("lib/graph")
local crowd = require("lib/people")
local chests = require("lib/chests")
local dungeon = require("lib/dungeon")
local terms = require("lib/terms")
local cfg = nvf.config
local lang = cfg.lang or "en"

-- A file or a quest that cannot be read is told of and left out: the others go on.
local function try(what, fn, ...)
	local ok, r = pcall(fn, ...)
	if not ok then
		nvf.warn(what .. " is left out: " .. tostring(r))
		return nil
	end
	return r
end

-- The TOML files of a folder, in name order: { { path = "quests/a", row = {...} }, ... }.
local function files(folder)
	local out = {}
	for _, name in nvf.files(folder) do
		local path = folder .. "/" .. name
		local row = try(path .. ".toml", nvf.toml, path)
		if row ~= nil then
			table.insert(out, { path = path, row = row })
		end
	end
	return out
end

-- The text `key` of a row in the server's language: `{ en = "...", ru = "..." }` (a file of
-- the editor's), or the older pair `key` and `key_ru`. An empty one is none.
local function words(row, key)
	local v = row[key]
	if type(v) == "table" then
		for _, l in { lang, "en", "ru" } do
			if (v[l] or "") ~= "" then
				return v[l]
			end
		end
		return nil
	end
	return row[key .. "_" .. lang] or v
end

-- Who gives and takes quests, by key: package.toml's givers, then the files.
local people, own = {}, {}
for key, g in cfg.givers or {} do
	people[key] = { name = words(g, "name"), status = g.topic }
end
for _, f in files("npcs") do
	local key = f.row.key or string.match(f.path, "[^/]+$")
	-- `at`: where it is, for the map (an objective's `at`, `p:journal`).
	people[key] = { name = words(f.row, "name"), status = f.row.status, at = if (f.row.npc or "") ~= "" then { npc = f.row.npc } else nil }
	-- One made in the editor: the server puts it in the world.
	if f.row.body ~= nil then
		own[key] = f.row
	end
end

-- The items made in the editor (§26.310), named as players read them: the game has them by
-- the Editor ID MPEItem_<id>.
local items = {}
for _, f in files("items") do
	local id = string.match(f.path, "[^/]+$")
	items[string.lower("MPEItem_" .. id)] = words(f.row, "name") or id
end
quest.items(items)

-- The places admins marked in the game (`/point`), for the diagrams' goals.
local points = {}
for _, f in files("points") do
	points[string.match(f.path, "[^/]+$")] = f.row
end
graph.set(points, people)
for key, row in own do
	local at = points[row.body.point or ""]
	people[key].at = if at then { tag = crowd.tag_of(key), cell = at.cell, x = at.x, y = at.y, z = at.z } else nil
	try("the NPC " .. key, crowd.define, key, row, points, people[key].name)
end
crowd.run()

-- The containers put into the world in the editor (lib/chests.luau, §26.295).
for _, f in files("chests") do
	local id = string.match(f.path, "[^/]+$")
	try("the container " .. id, chests.define, id, f.row, points)
end
chests.run()

-- The closed places the dungeons are in (lib/dungeon.luau, §26.289).
local places = {}
for _, f in files("places") do
	f.row.name = words(f.row, "name")
	places[f.row.id or string.match(f.path, "[^/]+$")] = f.row
end
dungeon.set(places, points)

-- The quests' rows: the files, then those of package.toml that no file has.
local rows, from = {}, {}
for _, f in files("quests") do
	local id = f.row.id or string.match(f.path, "[^/]+$")
	f.row.id = id
	if from[id] ~= nil then
		nvf.warn(string.format("%s.toml is left out: the quest %s is in %s.toml", f.path, id, from[id]))
	else
		from[id] = f.path
		-- A draft of the editor's: its topics are not in the plugin either.
		if not f.row.off then
			table.insert(rows, f.row)
		end
	end
end
for _, row in cfg.quests or {} do
	if from[row.id] == nil then
		table.insert(rows, row)
	else
		nvf.log(string.format("the quest %s is read from %s.toml, not from package.toml", row.id, from[row.id]))
	end
end

-- An empty text or list of a row says nothing.
local function given(v)
	return if v == "" or (type(v) == "table" and next(v) == nil) then nil else v
end

local function define(row)
	local def = table.clone(row)
	for k, v in row do
		def[k] = given(v)
	end
	for _, k in { "name", "about", "item_name", "target_name" } do
		def[k] = words(row, k)
	end
	-- A diagram's nodes, their texts in the server's language (none: nil).
	if def.nodes ~= nil then
		local nodes = {}
		for i, row_node in def.nodes do
			local node = {}
			for k, v in row_node do
				node[k] = given(v)
			end
			for _, k in { "text", "item_name", "target_name", "ask", "line", "refuse" } do
				node[k] = words(row_node, k)
			end
			-- The things to use, each with its own words.
			if node.uses ~= nil then
				node.uses = {}
				for j, row_use in row_node.uses do
					local use = table.clone(row_use)
					use.name = words(row_use, "name")
					node.uses[j] = use
				end
			end
			nodes[i] = node
		end
		def.nodes = nodes
	end
	-- A closed dungeon's difficulties, named in the server's language.
	if def.dungeon ~= nil then
		local d = table.clone(def.dungeon)
		d.tiers = {}
		for i, row_tier in def.dungeon.tiers or {} do
			local tier = table.clone(row_tier)
			tier.name = words(row_tier, "name")
			d.tiers[i] = tier
		end
		def.dungeon = d
	end
	-- Who may take it is in its fields (lib/terms.luau).
	if def.caps or def.xp or def.items or def.perks then
		def.reward = { caps = def.caps, xp = def.xp, items = def.items, perks = def.perks }
	end
	-- Where it is turned in, in words: who takes it, or its board. `talk` is told to its
	-- receiver and turned in, when it is (`done`), at its giver.
	local taker = if def.kind == "talk" then def.giver else def.receiver or def.giver
	local at = people[taker or ""]
	if at ~= nil then
		def.place = at.name
		def.place_at = at.at
	elseif (cfg.boards or {})[def.board or ""] ~= nil then
		def.place = words(cfg.boards[def.board], "name")
		def.place_at = given(cfg.boards[def.board].terminal)
	end
	if def.kind == "talk" and people[def.receiver or ""] ~= nil then
		def.goal_at = people[def.receiver].at
	end
	if def.kind == "talk" and def.target_name == nil and people[def.receiver or ""] ~= nil then
		def.target_name = people[def.receiver].name
	end
	quest.define(def)
end
for _, row in rows do
	try("the quest " .. tostring(row.id), define, row)
end
-- Quests written in Lua, for what a row cannot say: quests/<any>/<name>.luau, which calls
-- `require("lib/quest").define({ ... })` itself (lib/quest.luau).
for _, name in nvf.files("quests", "luau") do
	try("quests/" .. name .. ".luau", require, "quests/" .. name)
end

graph.run()
dungeon.run()

-- A giver's topic on how its quests stand, for a giver that names one.
for key, who in people do
	if (who.status or "") ~= "" then
		local ids, gives = {}, false
		for _, row in rows do
			if row.giver == key then
				gives = true
				if quest.exists(row.id) then
					table.insert(ids, row.id)
				end
			end
		end
		-- The editor's plugin has no such topic for an NPC of its own that gives nothing.
		if gives or own[key] == nil then
			quest.status_topic(who.status, ids)
		end
	end
end

-- Quests taken out of the server (the editor lists them): what a character still has of one
-- goes as it comes in, so a quest that is gone takes none of the character's variables.
local retired = {}
for _, id in (try("retired.toml", nvf.toml, "retired") or {}).ids or {} do
	if not quest.exists(id) then
		table.insert(retired, id)
		terms.free("q." .. id)
	end
end
if #retired > 0 then
	nvf.on("player_ready", function(p)
		for _, id in retired do
			quest.forget(p, id)
		end
	end)
end

-- The farms: a row of package.toml goes before a file with the same id, so a server whose
-- owner set its farm there keeps it.
local farms = {}
for _, row in cfg.farms or {} do
	farms[row.id] = true
	try("the farm " .. tostring(row.id), function()
		local def = table.clone(row)
		def.name = words(row, "name")
		farm.define(def)
	end)
end
for _, f in files("farms") do
	local def = table.clone(f.row)
	def.id = def.id or string.match(f.path, "[^/]+$")
	def.name = words(f.row, "name")
	if farms[def.id] then
		nvf.log(string.format("the farm %s is read from package.toml, not from %s.toml", def.id, f.path))
	else
		try(f.path .. ".toml", farm.define, def)
	end
end

quest.commands()
-- The player's farm in its Pip-Boy, beside its quests.
quest.pipboy_part(farm.pipboy)
-- A farm listed at a job board's terminal is behind a button of the board's window.
for _, b in cfg.boards or {} do
	local t = b.terminal
	if type(t) == "string" and t ~= "" and #farm.listed(t) > 0 then
		farm.share(t)
		quest.board_button(t, "farms", farm.title, function(p)
			farm.board(p, farm.listed(t))
		end)
	end
end
quest.boards(cfg.boards, cfg.jobs_command ~= false)

-- The notice board (lib/board.luau): its terminal is its own, not one of `boards`. Its four
-- files are one table to it; package.toml's `[config.notice]` goes before them.
local notice = cfg.notice
if notice == nil then
	notice = try("board/board.toml", nvf.toml, "board/board")
	if notice ~= nil and (notice.terminal or "") ~= "" then
		for _, part in { "courier", "bring" } do
			for k, v in try("board/" .. part .. ".toml", nvf.toml, "board/" .. part) or {} do
				notice[k] = v
			end
		end
		notice.warehouse = try("board/warehouses.toml", nvf.toml, "board/warehouses")
	end
end
if notice ~= nil and (notice.terminal or "") ~= "" then
	try("the notice board", board.start, notice)
end
farm.start()
