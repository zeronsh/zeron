-- Lane 03 Files: Save, Save As, autosave, compare, reload, recovery and Open
-- from the palette and the keyboard (reports/03-contract.md). The title bar's
-- file control (tab/file_session.luau chip) offers the same in a menu.
local F = require("../file_session")

local function linked(ctx: any): boolean
	local st = F.status(ctx.source.did)
	return st ~= nil and st.link ~= nil
end

local function open(ctx: any)
	local ok, zeron = pcall(function() return require("../../zeron") end)
	local panel = nil
	if ok and type(zeron) == "function" then
		local z = zeron("design-lab")
		panel = z.context("panel")
	end
	F.open_file(panel, nil)
end

return {
	id = "03-files",
	actions = function(ctx: any, add: any)
		F.toaster = ctx.toast
		local s = ctx.source
		local function need_link(): string?
			return if linked(ctx) then nil else "Save as design file first"
		end
		add({ section = "Design Lab", label = "Save", icon = "download", keys = { "Ctrl", "S" }, run = function() F.save(s) end })
		add({ section = "Design Lab", label = "Save as design file…", icon = "download", keys = { "Ctrl", "Shift", "S" }, run = function() F.save_as(s, false) end })
		add({ section = "Design Lab", label = "Save as design file with assets…", icon = "download", run = function() F.save_as(s, true) end })
		add({ section = "Design Lab", label = "Save a copy…", icon = "copy", run = function() F.save_copy(s) end })
		add({ section = "Design Lab", label = "Open design file or design file…", icon = "folder", keys = { "Ctrl", "O" }, run = function() open(ctx) end })
		add({ section = "Design Lab", label = "Toggle autosave", icon = "refresh", why = need_link, run = function()
			local st = F.status(s.did)
			if st and st.link then
				F.set_autosave(s, not st.link.autosave)
			end
		end })
		add({ section = "Design Lab", label = "Compare with file on disk", icon = "swap", why = need_link, run = function() F.compare(s) end })
		add({ section = "Design Lab", label = "Reload from disk", icon = "refresh", why = need_link, run = function()
			local st = F.status(s.did)
			if st and st.dirty then
				F.show(s.did, { kind = "reload" })
			else
				F.reload(s)
			end
		end })
		add({ section = "Design Lab", label = "Show file in folder", icon = "folder", why = need_link, run = function() F.reveal(s) end })
		add({ section = "Design Lab", label = "Keep as local copy", icon = "link", why = need_link, run = function() F.unlink(s) end })
		add({ section = "Design Lab", label = "Recovery copies", icon = "history", run = function() F.show(s.did, { kind = "recover" }) end })
	end,
	key = function(ctx: any, k: any): boolean
		F.toaster = ctx.toast
		if not k.cmd or k.alt then
			return false
		end
		local key = string.lower(tostring(k.key or ""))
		if key == "s" and k.shift then
			F.save_as(ctx.source, false)
			return true
		elseif key == "s" then
			F.save(ctx.source)
			return true
		elseif key == "o" and not k.shift then
			open(ctx)
			return true
		end
		return false
	end,
}
