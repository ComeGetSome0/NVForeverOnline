--!nonstrict
-- Quests and farms kept by the server (tools/online/server/scripts/README.md,
-- online-server.md §26.205). The simple ones are rows of package.toml (`[[config.quests]]`,
-- `[[config.farms]]`); one that needs more than a row can say is defined below, in Lua,
-- with the conditions of quest.luau.

local quest = require("quest")
local farm = require("farm")
local board = require("board")
local cfg = nvf.config

for _, row in cfg.quests or {} do
	local def = table.clone(row)
	-- The words of the server's language, where the row has them (`name_ru`, `about_ru`...).
	for _, k in { "name", "about", "item_name", "target_name" } do
		def[k] = row[k .. "_" .. (cfg.lang or "en")] or row[k]
	end
	-- A row's conditions: `level` (the least level) and `after` (a quest done before).
	def.need = {}
	if row.level then
		table.insert(def.need, quest.level(row.level))
	end
	if row.after then
		table.insert(def.need, quest.done(row.after))
	end
	if row.caps or row.xp or row.items then
		def.reward = { caps = row.caps, xp = row.xp, items = row.items }
	end
	-- Where it is turned in, in words: its giver, or its board.
	local at = (cfg.givers or {})[row.giver or ""] or (cfg.boards or {})[row.board or ""]
	if at ~= nil then
		def.place = at["name_" .. (cfg.lang or "en")] or at.name
	end
	quest.define(def)
end

-- A giver's topic on how its quests stand, for a giver that names one.
for key, g in cfg.givers or {} do
	if type(g.topic) == "string" and g.topic ~= "" then
		local ids = {}
		for _, row in cfg.quests or {} do
			if row.giver == key then
				table.insert(ids, row.id)
			end
		end
		quest.status_topic(g.topic, ids)
	end
end

for _, row in cfg.farms or {} do
	local def = table.clone(row)
	def.name = row["name_" .. (cfg.lang or "en")] or row.name
	farm.define(def)
end

-- A quest written in Lua, for what a row cannot say: its conditions and reward are
-- functions of the player.
--
-- quest.define({
--   id = "night_watch", name = "Night watch", kind = "kill",
--   match = "coyote", count = 5, party = true,
--   offer = "MPSheriffWatchOffer", done = "MPSheriffWatchDone",
--   need = { quest.level(4), quest.night(), quest.done("gecko_hides") },
--   reward = function(p) return { caps = 40 + p.level * 10, xp = 100 } end,
--   cooldown = 6 * 3600,
-- })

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
-- The notice board (board.luau): its terminal is its own, not one of `boards`.
if cfg.notice ~= nil and cfg.notice.terminal ~= nil and cfg.notice.terminal ~= "" then
	board.start(cfg.notice)
end
farm.start()
