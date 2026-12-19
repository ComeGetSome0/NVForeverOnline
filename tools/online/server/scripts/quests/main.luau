--!nonstrict
-- Quests and farms kept by the server (tools/online/server/scripts/README.md,
-- online-server.md §26.205). The simple ones are rows of package.toml (`[[config.quests]]`,
-- `[[config.farms]]`); one that needs more than a row can say is defined below, in Lua,
-- with the conditions of quest.luau.

local quest = require("quest")
local farm = require("farm")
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
	quest.define(def)
end

for _, row in cfg.farms or {} do
	farm.define(table.clone(row))
end

-- A quest written in Lua, for what a row cannot say: its conditions and reward are
-- functions of the player.
--
-- quest.define({
--   id = "night_watch", name = "Night watch", kind = "kill",
--   target = { "CrCoyote", "VCrTier1CoyoteDenMother" }, count = 5, party = true,
--   offer = "MPSheriffWatchOffer", done = "MPSheriffWatchDone",
--   need = { quest.level(4), quest.night(), quest.done("buster_smokes") },
--   reward = function(p) return { caps = 40 + p.level * 10, xp = 100 } end,
--   cooldown = 6 * 3600,
-- })

quest.commands()
quest.boards(cfg.boards, cfg.jobs_command ~= false)
farm.start()
