--!nonstrict
-- Quests and dialogues drawn as nodes and wires in the quest editor (online-server.md
-- §26.266; the fields: crates/nvf-quests/src/graph.rs). A kind of lib/quest.luau's, which
-- keeps the rest: who may take one, its cooldown, the journal, the commands.
--
-- A character that has taken one is at one node, kept in its variable `q.<id>.n`:
--   { n = "n3", k = 2, p = { "n1", "n2" }, u = { 1 } }  (kills made there; the nodes left
--   behind; which of a `use`'s things are used)
-- Before that, and in a plain dialogue, the talk's place lasts as long as the conversation.
-- A node's kinds: `talk`, the goals `fetch`, `kill`, `go` and `use`, and `end`.
--
-- Of a party's quest (`group`, lib/terms.luau) each member has its own place; those near
-- each other and at the same node go on together, whoever of them met the goal or answered.

local quest = require("lib/quest")
local terms = require("lib/terms")
local chests = require("lib/chests")
local say = quest.say

local G = {}

local LEAD = 0.9 -- a goal is looked at so long after it was come to: the counts are fresh then
local NEAR = 4000 -- a player so near to a point has its enemies appear
local FAR = 12000 -- and so far from it, go
local REFUSED = 30 -- seconds before an ending that was not paid is tried again
local AGAIN = 60 -- seconds before those who are left appear anew
local BODIES = 300 -- seconds the bodies stay once the goal is met
local TALK = 1.5 -- a talk's gates are asked four times a second: after so long it is another talk

local graphs = {}
local points = {}
local people = {}

-- `list`: the points' files by name; `who`: the NPCs by key.
function G.set(list, who)
	points = list
	people = who
end

-- The conversations: by character, whom with, when last asked, and by quest the node it is
-- at (a quest not taken) and the node opened (its answers are listed).
local talks = {}

local function talk_of(p, npc)
	local now = nvf.time.uptime()
	local t = talks[p.character_id]
	if t == nil or t.with ~= npc.reference or now - t.at > TALK then
		t = { with = npc.reference, at = now, node = {}, open = {} }
		talks[p.character_id] = t
	end
	t.at = now
	return t
end

local function kept(p, def)
	local v = p:vars()
	if v[quest.stage_key(def.id)] ~= "taken" then
		return nil
	end
	local at = v[quest.count_key(def.id)]
	-- A quest changed since: a node that is gone is the beginning again.
	if type(at) ~= "table" or def.by[at.n] == nil then
		return { n = def.start, k = 0, p = {} }
	end
	return at
end

local function keep(p, def, at)
	p:vars()[quest.count_key(def.id)] = at
end

-- The player and those who do the quest with it and are at the same node.
local function together(p, def)
	local at = kept(p, def)
	local out = {}
	for i, m in quest.company(p, def) do
		local there = if i == 1 or at == nil then nil else kept(m, def)
		if i == 1 or (there ~= nil and there.n == at.n) then
			table.insert(out, m)
		end
	end
	return out
end

-- When a character came to its node, for LEAD.
local came = {}
local function came_key(p, def)
	return p.character_id .. "/" .. def.id
end

-- The tag of a player's enemies. A character's name may be longer than a tag: a number
-- made of it instead.
local function tag_of(p, def)
	local n = 5381
	for _, b in { string.byte(p.character_id, 1, -1) } do
		n = (n * 33 + b) % 4294967296
	end
	return string.format("q:%s:%08x", def.id, n)
end

-- The enemies out for a player's goal: by tag, when they last appeared, at which node and
-- whom for.
local out = {}

local function away(p, def)
	local tag = tag_of(p, def)
	if out[tag] ~= nil then
		out[tag] = nil
		nvf.world.despawn(tag)
	end
end

local function spot(name)
	local at = points[name or ""]
	return if at == nil then nil else { cell = at.cell, x = at.x, y = at.y, z = at.z, yaw = at.yaw }
end

-- A node's words for the Pip-Boy; `n`: how far a count is.
local function words(def, node, n)
	local count = if node.kind == "fetch" or node.kind == "kill" then node.count or 1 elseif node.kind == "use" then #node.uses else nil
	local text
	if node.text ~= nil then
		text = node.text
	elseif node.kind == "talk" then
		text = say("goal_talk", (people[node.npc] or {}).name or node.npc)
	elseif node.kind == "fetch" then
		return say("pip_goal", node.item_name or quest.item_name(node.item), n or count, count)
	elseif node.kind == "kill" then
		local whom = node.target_name
		if whom == nil then
			local list = {}
			for _, s in node.spawn or {} do
				table.insert(list, s[1])
			end
			for _, l in { node.targets or {}, node.matches or {}, node.names or {} } do
				for _, e in l do
					table.insert(list, e)
				end
			end
			whom = table.concat(list, ", ")
		end
		return say("goal_kill", count, whom) .. (if n then string.format(" (%d/%d)", n, count) else "")
	elseif node.kind == "go" then
		text = say("goal_go", (points[node.point or ""] or {}).name or node.point)
	elseif node.kind == "use" then
		-- Three valves are named once.
		local list = {}
		for _, u in node.uses do
			if table.find(list, u.shown) == nil then
				table.insert(list, u.shown)
			end
		end
		text = say("goal_use", table.concat(list, ", "))
	else
		text = say("goal_end")
	end
	return if count and count > 1 and n then say("pip_goal", text, n, count) else text
end

-- Where a node's goal is, for the map (an objective's `at`); nil: nowhere in particular.
-- `used`: which of its things are used: the first of the others is where to go.
local function goal_at(node, used)
	if node.kind == "talk" then
		return (people[node.npc] or {}).at
	elseif node.kind == "go" or node.kind == "kill" then
		return spot(node.point)
	elseif node.kind == "use" then
		for i, u in node.uses do
			if table.find(used or {}, i) == nil then
				local at = u.tag and spot(u.point)
				if at then
					at.tag = u.tag
				end
				return at or u.key
			end
		end
	end
	return nil
end

local function far(p, def, node, at)
	if node.kind == "fetch" then
		return math.min(quest.held(p, def, node.item), node.count or 1)
	elseif node.kind == "kill" then
		return math.min(at.k or 0, node.count or 1)
	elseif node.kind == "use" then
		return math.min(#(at.u or {}), #node.uses)
	end
	return nil
end

function G.progress(p, def)
	local at = kept(p, def)
	return if at then #(at.p or {}) else 0, #def.nodes
end

function G.words(p, def)
	local at = kept(p, def)
	if at == nil then
		return ""
	end
	local node = def.by[at.n]
	return words(def, node, far(p, def, node, at))
end

function G.objectives(p, def)
	local at = kept(p, def)
	local list = {}
	if at == nil then
		return list
	end
	for _, id in at.p or {} do
		local node = def.by[id]
		if node ~= nil and id ~= at.n then
			table.insert(list, { text = words(def, node), done = true })
		end
	end
	table.insert(list, { text = G.words(p, def), done = false, at = goal_at(def.by[at.n], at.u) })
	return list
end

-- Move a character that has the quest to node `id`; at an ending the quest is done. `ends`:
-- the endings come to are put there for one exchange (`quest.settle`), else each is its own.
local function go(p, def, id, ends)
	local node = def.by[id]
	local was = kept(p, def)
	if node == nil or was == nil then
		return
	end
	local left = def.by[was.n]
	if left ~= nil and left.spawn ~= nil then
		-- The bodies can be searched for a while; who is left standing goes with them.
		local tag, stamp = tag_of(p, def), out[tag_of(p, def)]
		if stamp ~= nil then
			stamp.met = true
			nvf.after(BODIES, function()
				if out[tag] == stamp then
					out[tag] = nil
					nvf.world.despawn(tag)
				end
			end)
		end
	end
	if node.kind == "end" then
		-- It stays at its node until the exchange is made, in a frame's time.
		came[came_key(p, def)] = nvf.time.uptime() + REFUSED
		table.insert(ends, { p, { caps = node.caps, xp = node.xp, items = node.items, perks = node.perks } })
		return
	end
	local path = was.p or {}
	-- A line for each goal behind, the last way through it.
	if left ~= nil and left.id ~= id and (left.kind ~= "talk" or left.text ~= nil) then
		local i = table.find(path, left.id)
		if i ~= nil then
			table.remove(path, i)
		end
		table.insert(path, left.id)
	end
	local again = table.find(path, id)
	if again ~= nil then
		table.remove(path, again)
	end
	keep(p, def, { n = id, k = 0, p = path })
	came[came_key(p, def)] = nvf.time.uptime()
	-- In the middle of a talk the lines say it.
	if left == nil or not (left.kind == "talk" and node.kind == "talk" and left.npc == node.npc) then
		p:notify(def.name .. ": " .. words(def, node, nil))
	end
end

-- Move the player on, and those who are at it together.
local function go_on(p, def, id)
	local ends = {}
	for _, m in together(p, def) do
		go(m, def, id, ends)
	end
	if #ends > 0 then
		quest.settle(def, ends, {}, {}, nil)
	end
end

-- quest.start: at the beginning (its variable is cleared before).
function G.begin(p, def)
	keep(p, def, { n = def.start, k = 0, p = {} })
	came[came_key(p, def)] = nvf.time.uptime()
end

function G.left(p, def)
	away(p, def)
	came[came_key(p, def)] = nil
end

-- The node of the talk the player has with `npc` about `def`, and the talk; nil: none.
local function at_node(p, def, npc)
	local t = talk_of(p, npc)
	local at = kept(p, def)
	if at ~= nil then
		return def.by[at.n], t, true
	end
	if not quest.can_take(p, def.id) then
		return nil, t, false
	end
	return def.by[t.node[def.id] or def.start], t, false
end

-- Whether the player may choose answer `a`, or use the things of node `a`: what it asks for.
local function may(p, def, a)
	if a.level and p.level < a.level then
		return false
	end
	if (a.skill or "") ~= "" and (p:av(a.skill) or 0) < (a.skill_min or 0) then
		return false
	end
	if (a.after or "") ~= "" and p:vars()[quest.stage_key(a.after)] ~= "done" then
		return false
	end
	for _, list in { a.has or {}, a.take or {} } do
		for _, it in list do
			if quest.held(p, def, it[1]) < it[2] then
				return false
			end
		end
	end
	return true
end

local function chosen(p, def, node, a, npc)
	local now, t, taken = at_node(p, def, npc)
	-- The list may be a quarter second old, and an answer's exchange under way.
	if now ~= node or t.busy or not may(p, def, a) then
		return
	end
	t.open[def.id] = nil
	local next = def.by[a.next or ""]
	local on = next ~= nil and next.kind == "talk" and next.npc == node.npc
	if next ~= nil and not taken and not on then
		if not quest.start(p, def.id) then
			return
		end
		taken = true
	end
	local function onward()
		if next == nil or (a.bye and on and not taken) then
			-- Left: a talk not taken begins anew.
			t.node[def.id] = nil
			return
		end
		if taken then
			go_on(p, def, next.id)
		else
			t.node[def.id] = next.id
		end
		if on and not a.bye then
			-- The talk goes on; after a goodbye the next one opens the node.
			t.open[def.id] = next.id
		end
	end
	-- What it takes and gives is one exchange, and the talk goes on once it is made; an ending's
	-- reward is in the same one, so nobody pays for an ending that is not given.
	local takes, gains = {}, {}
	for _, it in a.take or {} do
		for _, held in quest.from_held(p, def, it[1], it[2]) do
			table.insert(takes, held)
		end
	end
	-- A thing given is one, for who answered; the pay is each one's.
	if #(a.give or {}) > 0 then
		table.insert(gains, { p, { items = a.give } })
	end
	if (a.caps or 0) > 0 or (a.xp or 0) > 0 then
		for _, m in if taken then together(p, def) else { p } do
			table.insert(gains, { m, { caps = a.caps, xp = a.xp } })
		end
	end
	if #takes == 0 and #gains == 0 then
		onward()
		return
	end
	t.busy = true
	if taken and next ~= nil and next.kind == "end" then
		local ends = {}
		for _, m in together(p, def) do
			go(m, def, next.id, ends)
		end
		quest.settle(def, ends, takes, gains, function()
			t.busy = nil
		end)
		return
	end
	quest.trade("quest " .. def.id, takes, gains, function(ok, why)
		t.busy = nil
		if ok then
			onward()
		else
			nvf.warn("the quest " .. def.id .. ": an answer of " .. p.name .. " is not taken: " .. why)
		end
	end)
end

-- What stands at a point for a `use` (lib/chests.luau keeps it there): by point, its record.
local stood = {}

-- A `use`'s things: `key`, a placed one as the server names it back; `tag`, one the quest
-- puts at a point; `shown`, its name.
local function things(def, node)
	node.uses = node.uses or {}
	assert(#node.uses > 0, "quest.define: " .. def.id .. ": " .. node.id .. " has nothing to use")
	for _, u in node.uses do
		local like, thing = u.like or {}, u.thing or {}
		if (like.edid or "") ~= "" then
			local id = "@" .. (u.point or "")
			assert(points[u.point or ""] ~= nil, "quest.define: " .. def.id .. ": " .. node.id .. " has a thing at no point")
			assert(stood[id] == nil or stood[id] == like.edid, "quest.define: " .. def.id .. ": " .. tostring(stood[id]) .. " stands at the point " .. u.point .. " already")
			u.shown = u.name or like.edid
			if stood[id] == nil then
				stood[id] = like.edid
				chests.define(id, { point = u.point, like = like, name = u.shown }, points)
			end
			u.tag = chests.tag_of(id)
		else
			local key = if (thing.edid or "") ~= "" then thing.edid else string.format("%s:%06X", thing.plugin or "", thing.form or 0)
			u.key = string.lower(key)
			u.shown = u.name or key
			nvf.world.use(u.key)
		end
	end
end

function G.define(def)
	assert(type(def.nodes) == "table" and #def.nodes > 0, "quest.define: " .. def.id .. " has no nodes")
	def.by = {}
	for _, node in def.nodes do
		def.by[node.id] = node
		if node.kind == "use" then
			things(def, node)
		elseif node.kind == "kill" then
			node.count = node.count or 1
			node.target = node.target or {}
			node.match = node.match or {}
			-- Its kills are told as a quest's are (`quest.matches`).
			local own = { id = def.id, target = node.target, match = node.match, names = node.names }
			quest.victims(own)
			node.targets, node.matches, node.names_lower = own.targets, own.matches, own.names_lower
			if node.spawn ~= nil and #node.spawn == 0 then
				node.spawn = nil
			end
		end
	end
	assert(def.by[def.start or ""] ~= nil, "quest.define: " .. def.id .. " begins at no node")
	for _, node in def.nodes do
		for _, a in node.answers or {} do
			assert((a.next or "") == "" or def.by[a.next] ~= nil, "quest.define: " .. def.id .. ": " .. node.id .. " leads to no node")
		end
		if node.kind == "talk" then
			local ask = node.ask ~= nil
			-- Why the quest cannot be taken is told where it begins.
			local function offered(p)
				if node.id == def.start and kept(p, def) == nil then
					quest.offered(p, def.id)
				end
			end
			if ask then
				nvf.dialogue.gate(node.topic, function(p, npc)
					offered(p)
					local now, t = at_node(p, def, npc)
					return now == node and t.open[def.id] ~= node.id
				end)
				nvf.dialogue.on(node.topic, function(p, npc)
					local now, t = at_node(p, def, npc)
					if now == node then
						t.open[def.id] = node.id
					end
				end)
			end
			for _, a in node.answers or {} do
				nvf.dialogue.gate(a.topic, function(p, npc)
					if not ask then
						offered(p)
					end
					local now, t = at_node(p, def, npc)
					return now == node and (not ask or t.open[def.id] == node.id) and may(p, def, a)
				end)
				nvf.dialogue.on(a.topic, function(p, npc)
					chosen(p, def, node, a, npc)
				end)
			end
		end
	end
	table.insert(graphs, def)
end

-- Enemies at a kill's point while its player is near.
local function enemies(p, def, node, at)
	local where = spot(node.point)
	if where == nil then
		return
	end
	local tag = tag_of(p, def)
	local d = p:distance(where)
	local there = out[tag]
	if there ~= nil and there.node ~= node.id then
		-- Another goal's of this quest.
		away(p, def)
		return
	end
	if d == nil or d > FAR then
		if there ~= nil then
			away(p, def)
		end
		return
	end
	local now = nvf.time.uptime()
	if d > NEAR or (there ~= nil and (now - there.at < AGAIN or (nvf.world.alive(tag) or 0) > 0)) then
		return
	end
	-- A party's are those of one of its members.
	if def.group and there == nil and p.party ~= nil then
		for _, m in p:party_members() do
			local theirs = m.character_id ~= p.character_id and out[tag_of(m, def)]
			if theirs and theirs.node == node.id and not theirs.met then
				return
			end
		end
	end
	-- Those of the last start of the server, or bodies, first.
	nvf.world.despawn(tag)
	out[tag] = { at = now, node = node.id, who = p.character_id, quest = def.id }
	local left, skip = (node.count or 1) - (at.k or 0), at.k or 0
	for _, s in node.spawn do
		local n = math.max(0, s[2] - skip)
		skip = math.max(0, skip - s[2])
		n = math.min(n, left)
		left -= n
		if n > 0 then
			nvf.world.spawn(s[1], n, where, tag)
		end
	end
end

-- Each second: the goals met, by who is in the world.
local function look()
	local now = nvf.time.uptime()
	local here = {}
	for _, p in nvf.players.all() do
		if p.ready and p.character_id ~= nil then
			here[p.character_id] = true
			for _, def in graphs do
				local at = kept(p, def)
				local node = at and def.by[at.n]
				if node ~= nil and not p.dead and now - (came[came_key(p, def)] or 0) >= LEAD then
					if node.kind == "fetch" then
						if far(p, def, node, at) >= (node.count or 1) then
							go_on(p, def, node.next)
						end
					elseif node.kind == "go" then
						local where = spot(node.point)
						local d = where and p:distance(where)
						if d ~= nil and d <= (node.radius or 600) then
							go_on(p, def, node.next)
						end
					elseif node.kind == "use" then
						if #(at.u or {}) >= #node.uses then
							go_on(p, def, node.next)
						end
					elseif node.kind == "kill" then
						if (at.k or 0) >= (node.count or 1) then
							go_on(p, def, node.next)
						elseif node.spawn ~= nil then
							enemies(p, def, node, at)
						end
					end
				end
			end
		end
	end
	-- Who has left takes the enemies along.
	for tag, there in table.clone(out) do
		if not here[there.who] then
			out[tag] = nil
			nvf.world.despawn(tag)
		end
	end
	for who in table.clone(talks) do
		if not here[who] then
			talks[who] = nil
		end
	end
end

local function credit(p, def, node, at)
	at.k = (at.k or 0) + 1
	if at.k > (node.count or 1) then
		return
	end
	keep(p, def, at)
	p:notify(def.name .. ": " .. words(def, node, at.k))
end

local function killed(killer, victim)
	local there = victim.tag and out[victim.tag]
	for _, def in graphs do
		if there ~= nil then
			-- One of a player's own: whoever killed it.
			local p = if there.quest == def.id then nvf.players.by_character(there.who) else nil
			local at = p and kept(p, def)
			local node = at and def.by[at.n]
			if node ~= nil and node.kind == "kill" and node.spawn ~= nil and there.node == node.id then
				for _, m in together(p, def) do
					credit(m, def, node, kept(m, def))
				end
			end
		elseif killer ~= nil then
			local function count(p)
				local at = kept(p, def)
				local node = at and def.by[at.n]
				if node ~= nil and node.kind == "kill" and node.spawn == nil and quest.matches(node, victim) then
					credit(p, def, node, at)
				end
				return node
			end
			count(killer)
			if def.group then
				for i, m in terms.company(killer) do
					if i > 1 then
						count(m)
					end
				end
			elseif killer.party ~= nil then
				for _, m in killer:party_members() do
					if m.character_id ~= killer.character_id and m.cell == killer.cell then
						local at = kept(m, def)
						local node = at and def.by[at.n]
						if node ~= nil and node.party then
							count(m)
						end
					end
				end
			end
		end
	end
end

-- The exchanges under way for a thing used, by character and quest.
local paying = {}

-- A player used thing `i` of its goal: what that takes and gives is one exchange, and it
-- counts, for those who do the quest together, once the exchange is made.
local function use(p, def, node, i)
	local at, key = kept(p, def), came_key(p, def)
	if at == nil or table.find(at.u or {}, i) ~= nil or paying[key] then
		return
	end
	if not may(p, def, node) then
		p:notify(def.name .. ": " .. (node.refuse or say("use_need")))
		return
	end
	local function count()
		for _, m in together(p, def) do
			local on = kept(m, def)
			-- Copied by hand: a list out of the store cannot be cloned (its metatable is protected).
			local u = {}
			for _, k in on and on.u or {} do
				table.insert(u, k)
			end
			if on ~= nil and on.n == node.id and table.find(u, i) == nil then
				table.insert(u, i)
				on.u = u
				keep(m, def, on)
				-- The last one: the next step says so (`look`).
				if #u < #node.uses then
					m:notify(def.name .. ": " .. words(def, node, #u))
				end
			end
		end
	end
	local takes, gains = {}, {}
	for _, it in node.take or {} do
		for _, held in quest.from_held(p, def, it[1], it[2]) do
			table.insert(takes, held)
		end
	end
	if #(node.give or {}) > 0 then
		table.insert(gains, { p, { items = node.give } })
	end
	if #takes == 0 and #gains == 0 then
		count()
		return
	end
	paying[key] = true
	quest.trade("quest " .. def.id, takes, gains, function(ok, why)
		paying[key] = nil
		if ok then
			count()
		else
			nvf.warn("the quest " .. def.id .. ": what " .. p.name .. " used is not counted: " .. why)
		end
	end)
end

local function used(p, what)
	for _, def in graphs do
		local at = kept(p, def)
		local node = at and def.by[at.n]
		if node ~= nil and node.kind == "use" then
			for i, u in node.uses do
				if (u.tag ~= nil and u.tag == what.tag) or (u.key ~= nil and u.key == what.name) then
					use(p, def, node, i)
					break
				end
			end
		end
	end
end

function G.run()
	if #graphs > 0 then
		nvf.every(1, look)
		nvf.on("kill", killed)
		nvf.on("use", used)
	end
end

quest.kinds.graph = G
return G
