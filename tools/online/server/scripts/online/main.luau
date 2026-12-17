--!strict
-- /online (tools/online/server/scripts/README.md): who is on the server, their levels and where
-- they are, in a window; typed at the console it prints the list.

local function lines(): { string }
	local out = {}
	for _, p in nvf.players.all() do
		local where = if p.cell_name ~= "" then p.cell_name else p.cell
		local state = if not p.ready then " (joining)" elseif p.dead then " (dead)" else ""
		table.insert(out, `{p.name}, level {p.level}, {where}{state}`)
	end
	return out
end

nvf.command("online", { help = "who is on the server" }, function(p, _args, _line)
	local list = lines()
	local title = `{nvf.players.count()} of {nvf.players.max()} players online`
	if p == nil then
		nvf.log(title)
		for _, l in list do
			nvf.log("  " .. l)
		end
		return
	end
	p:window({ id = "online", title = title, text = "Game hour " .. string.format("%.1f", nvf.world.hour()), list = list, buttons = { { id = "close", label = "Close" } } })
end)
