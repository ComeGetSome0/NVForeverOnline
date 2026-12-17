--!strict
-- A daily reward (tools/online/server/scripts/README.md): once every `hours` of real time each
-- character gets `caps` caps and `count` x `item`. The last time is kept in the
-- package's store, by character, so a restart forgets nothing.

local cfg = nvf.config
local hours: number = cfg.hours or 20
local wait = hours * 3600

local function left_words(secs: number): string
	local m = math.ceil(secs / 60)
	if m < 60 then
		return `{m} min`
	end
	return `{math.floor(m / 60)} h {m % 60} min`
end

-- Give the reward if it is due; the answer says what happened.
local function claim(p): string
	local key = "last:" .. p.character_id
	local last = nvf.store.get(key) or 0
	local now = nvf.time.real()
	if now - last < wait then
		return "Your daily reward is ready again in " .. left_words(wait - (now - last))
	end
	nvf.store.set(key, now)
	if (cfg.caps or 0) > 0 then
		p:give("Caps001", cfg.caps, "daily reward")
	end
	if cfg.item and cfg.item ~= "" and (cfg.count or 0) > 0 then
		p:give(cfg.item, cfg.count, "daily reward")
	end
	nvf.log(`{p.name} took the daily reward`)
	return `Daily reward: {cfg.caps} caps` .. ((cfg.item ~= "" and ` and {cfg.count} x {cfg.item}`) or "")
end

nvf.on("player_ready", function(p)
	-- A moment after it comes into the world, so the words are seen.
	nvf.after(3, function()
		if p.valid then
			local said = claim(p)
			if string.sub(said, 1, 6) == "Daily " then
				p:notify(said)
			end
		end
	end)
end)

nvf.command("daily", { help = "your daily reward, or when it is ready again" }, function(p, _args, _line)
	if p == nil then
		nvf.log("/daily is a player's command")
		return
	end
	p:notify(claim(p))
end)
