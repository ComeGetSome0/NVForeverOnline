--!nonstrict
-- The terms of a quest (online-server.md §26.288; the same fields as `Terms` in
-- crates/nvf-quests/src/terms.rs): who may take it, whether a party takes it together, and
-- how long until it can be taken again. They are of no quest in particular: whatever is
-- taken by players (a quest, a farm) hands its table of them and a key of its own.
--
--   level = 5                 the least level
--   after = "gecko_hides"     a quest done before (once)
--   faction = "*"             of any players' faction; a name: of that one
--   cooldown = 3600           seconds until it can be taken again (none: the caller's matter)
--   cooldown_shared = true    for everyone on the server, not only for who did it
--   group = true              a party takes it together, those of it who are near
--   group_min = 2             so many of them at least (2 when left out; 1: alone too)
--
-- `check(p, key, t)`           may this player take it: true, or false, why, and which term
-- `gather(p, t, can)`          who takes it with this player, and who stays behind and why
-- `begin(list, key, t)`        those took it: a shared cooldown runs from now on
-- `finish(p, key, t)`          one of them did it: its cooldown runs
-- `drop(p, key)`               one of them gave it up
-- `wait(p, key, t)`            seconds until the player can take it, and whether that is the
--                              shared cooldown alone; nil: none runs
--
-- **A shared cooldown** runs from the taking, so that one player (or party) at a time is at
-- it, and anew from the end. All who took it giving it up ends it. It is kept in the
-- package's store: a reload or a restart does not end it.

local T = {}

local NEAR = 8192 -- two cells of the world: a party's members so near take part [design]
local GROUP_MIN = 2

local WORDS = {
	en = {
		wait = "You can take this quest again in %s",
		wait_shared = "Someone has taken this already: free in %s",
		need_level = "You need level %d",
		need_quest = "Another quest comes first",
		need_faction = "You need to be in a faction",
		need_faction_named = "Only for the faction %s",
		need_party = "Only for a party: %d players at least",
		need_group = "Your party needs %d players near you who can take it, there are %d",
	},
	ru = {
		wait = "Этот квест можно взять снова через %s",
		wait_shared = "Это уже взяли другие: свободно через %s",
		need_level = "Нужен уровень %d",
		need_quest = "Сначала выполни другой квест",
		need_faction = "Нужно состоять во фракции",
		need_faction_named = "Только для фракции %s",
		need_party = "Только для группы: игроков не меньше %d",
		need_group = "Нужно, чтобы рядом были игроки твоей группы, которые могут его взять: не меньше %d, сейчас %d",
	},
}
local W = WORDS[nvf.config.lang or "en"] or WORDS.en

local function say(key, ...)
	return string.format(W[key], ...)
end

-- Seconds as words: "45 s", "12 min", "3 h 20 min".
function T.time_words(secs)
	if secs < 60 then
		return string.format("%d s", math.max(1, math.ceil(secs)))
	end
	local m = math.ceil(secs / 60)
	if m < 60 then
		return string.format("%d min", m)
	end
	return string.format("%d h %d min", math.floor(m / 60), m % 60)
end

-- Conditions: functions of the player answering true, or false and why.

function T.level(n)
	return function(p)
		return p.level >= n, say("need_level", n)
	end
end

-- The quest `id` was done (once).
function T.done(id)
	return function(p)
		return p:vars()["q." .. id] == "done", W.need_quest
	end
end

-- The players' faction it is of: `name` in any case of letters, or any at all ("*").
function T.faction(name)
	return function(p)
		local own = p.faction
		if name == "*" then
			return own ~= nil, W.need_faction
		end
		return own ~= nil and string.lower(own) == string.lower(name), say("need_faction_named", name)
	end
end

local function shared_key(key)
	return "cooldown:" .. key
end

-- The shared cooldown of `key`: { due = real seconds, by = characters who are at it }.
local function shared_of(key)
	local s = nvf.store.get(shared_key(key))
	return if type(s) == "table" and type(s.due) == "number" then s else nil
end

function T.wait(p, key, t)
	local own = p:timer_left(key)
	local s = if t.cooldown_shared and (t.cooldown or 0) > 0 then shared_of(key) else nil
	local left = if s ~= nil then s.due - nvf.time.real() else 0
	if left > 0 and left > (own or 0) then
		return left, own == nil
	elseif own ~= nil then
		return own, false
	end
	return nil
end

function T.check(p, key, t)
	local left, shared = T.wait(p, key, t)
	if left ~= nil then
		return false, say(if shared then "wait_shared" else "wait", T.time_words(left)), if shared then "shared" else "cooldown"
	end
	for _, c in { { "level", T.level }, { "after", T.done }, { "faction", T.faction } } do
		local term = t[c[1]]
		if term ~= nil and term ~= "" then
			local ok, why = c[2](term)(p)
			if not ok then
				return false, why, c[1]
			end
		end
	end
	return true
end

-- Whether `m` is by `p`'s side: in its cell, or not far from it in the same world.
function T.near(p, m)
	if (p.cell or "") ~= "" and m.cell == p.cell then
		return true
	end
	local at = m.pos
	if at == nil or (m.place or "") == "" then
		return false
	end
	local d = p:distance({ cell = m.place, x = at.x, y = at.y, z = at.z })
	return d ~= nil and d <= NEAR
end

-- The player and those of its party who are in the world, alive and near; the player first.
function T.company(p)
	local out = { p }
	if p.party ~= nil then
		for _, m in p:party_members() do
			if m.character_id ~= p.character_id and m.ready and not m.dead and T.near(p, m) then
				table.insert(out, m)
			end
		end
	end
	return out
end

-- Who takes it as `p` does, `p` (who may take it) first: { players }, nil, { { player, why } }
-- with those left behind; or nil and why it cannot be taken. `can(m)` says whether a member
-- may take it: true, or false, why, and true for one who is at it already (it counts among
-- the players the group needs, and takes nothing).
function T.gather(p, t, can)
	if not t.group then
		return { p }, nil, {}
	end
	local least = math.max(1, t.group_min or GROUP_MIN)
	if p.party == nil and least > 1 then
		return nil, say("need_party", least), {}
	end
	local list, n, behind = { p }, 1, {}
	for _, m in T.company(p) do
		if m.character_id ~= p.character_id then
			local ok, why, has = can(m)
			if ok then
				table.insert(list, m)
			end
			if ok or has then
				n += 1
			else
				table.insert(behind, { m, why })
			end
		end
	end
	if n < least then
		return nil, say("need_group", least, n), behind
	end
	return list, nil, behind
end

function T.begin(list, key, t)
	if not t.cooldown_shared or (t.cooldown or 0) <= 0 then
		return
	end
	local by = {}
	for _, p in list do
		table.insert(by, p.character_id)
	end
	nvf.store.set(shared_key(key), { due = nvf.time.real() + t.cooldown, by = by })
end

function T.finish(p, key, t)
	if (t.cooldown or 0) <= 0 then
		return
	end
	p:timer(key, t.cooldown)
	if t.cooldown_shared then
		-- Nobody is named: a member of the same party giving it up later ends nothing.
		nvf.store.set(shared_key(key), { due = nvf.time.real() + t.cooldown })
	end
end

function T.drop(p, key)
	local s = shared_of(key)
	local i = s and s.by and table.find(s.by, p.character_id)
	if i == nil then
		return
	end
	table.remove(s.by, i)
	if #s.by == 0 then
		T.free(key)
	else
		nvf.store.set(shared_key(key), s)
	end
end

-- The player's own cooldown is over; everyone's is.
function T.forget(p, key)
	p:timer(key, nil)
end

function T.free(key)
	if shared_of(key) ~= nil then
		nvf.store.set(shared_key(key), nil)
	end
end

return T
