--!nonstrict
-- Lane 14: palette rows, context menu rows and an inspector section for
-- linked libraries (reports/CONTRACT-01.md extension point). The panel and
-- dialogs live in tab/libraries.luau.
local ui = require("../pointer").ui
local Libraries = require("../libraries")

-- The library a full id ("prefix:id") comes from, by its prefix.
local function prefix_of(id: any): string?
	if type(id) ~= "string" then
		return nil
	end
	return string.match(id, "^([^:/]+):")
end

-- This editor's view of the source: two tabs on one Design share the
-- source, each Shell has its own ctx (tab/library_nav.luau).
local function src(ctx: any): any
	return Libraries.for_ctx(ctx, ctx.source)
end

-- The Libraries tab of this editor.
local function open_tab(ctx: any, view: string)
	Libraries.show(src(ctx), view)
end

-- The selected Instance's component ref, read from the board's items.
local function ref_of(ctx: any, id: string): string?
	for _, r in ctx.source.roots:peek() do
		for _, it in r.nodes do
			if it.id == id then
				return it.inst
			end
		end
	end
	return nil
end

return {
	id = "14-libraries",
	actions = function(ctx: any, add: any)
		add({ section = "Components", label = "Libraries", icon = "folder", run = function()
			open_tab(ctx, "libraries")
		end })
		add({ section = "Components", label = "Publish as library", icon = "folder", run = function()
			ctx.source.lib_call("libraries", {}, function(s)
				Libraries.publish(src(ctx), s.own)
			end)
		end })
		add({ section = "Components", label = "Import library file", icon = "download", run = function()
			Libraries.import_file(src(ctx), nil)
		end })
		add({ section = "Components", label = "Manage variables", icon = "braces", run = function()
			open_tab(ctx, "variables")
		end })
		add({ section = "Components", label = "Update all libraries", icon = "refresh", run = function()
			ctx.source.lib_call("libraries", {}, function(s)
				local n = 0
				for _, lib in s.linked do
					if lib.update and not lib.pin and not lib.missing then
						n += 1
						Libraries.update(src(ctx), lib, nil)
					end
				end
				if n == 0 then
					ctx.toast("All libraries are up to date")
				end
			end)
		end })
	end,
	context_menu = function(ctx: any, ids: { string }, add: any)
		if #ids ~= 1 then
			return
		end
		local ref = ref_of(ctx, ids[1])
		local p = prefix_of(ref)
		if not p then
			return
		end
		Libraries.claim_nav()
		src(ctx) -- (the person is using this editor)
		add("Show in Libraries", nil, function()
			open_tab(ctx, "libraries")
		end)
	end,
	inspector = function(ctx: any, ids: { string })
		if #ids ~= 1 then
			return nil
		end
		local ref = ref_of(ctx, ids[1])
		local p = prefix_of(ref)
		if not p then
			return nil
		end
		-- (no touch here: a shared selection redraws every editor's inspector)
		Libraries.claim_nav()
		local L, Kit, Look = ctx.L, ctx.Kit, ctx.Look
		return ui.component(function(): Node
			local info = ui.use_state(nil :: any)
			ctx.source.lib_call("libraries", {}, function(s)
				for _, lib in s.linked do
					if lib.prefix == p then
						info:set({ lib = lib, status = s })
						return
					end
				end
				info:set({ missing = true })
			end, function() end)
			return ui.presence(function(): string
				local i = info:get()
				if not i then
					return "wait"
				end
				if i.missing then
					return "gone"
				end
				return `{i.lib.lid}:{i.lib.rev}:{i.lib.latest}:{i.lib.pin}:{i.lib.missing}`
			end, function(which: string): Node
				local i = info:peek()
				if which == "wait" or not i then
					return ui.div {}
				end
				if which == "gone" then
					return Kit.section(L, "Library", nil, {
						ui.row { id = "p14-inspector", w_full = true, gap = 6, items = "center",
							ui.div { color = L.danger, Kit.icon("alert", 14) },
							ui.text { "Its library isn't imported", text_size = 12, color = L.danger, font = Look.UI, truncate = true, min_w = 0, grow = 1 },
						},
					})
				end
				local lib = i.lib
				local rows = {
					ui.row {
						id = "p14-inspector",
						w_full = true,
						gap = 6,
						items = "center",
						ui.div { color = if lib.missing then L.danger else L.accent, shrink = 0, Kit.icon(if lib.missing then "alert" else "folder", 14) },
						ui.text { lib.name, text_size = 12, weight = 500, color = L.fg, font = Look.UI, truncate = true, min_w = 0, grow = 1 },
						ui.text { if lib.pin then `Pinned r{lib.rev}` else `r{lib.rev}`, text_size = 11, color = L.muted, font = Look.UI, shrink = 0 },
					},
				}
				if lib.missing then
					table.insert(rows, Kit.button(L, { id = "p14-inspector-locate", label = "Locate library", icon = "search", w = "100%", on_click = function()
						Libraries.locate(src(ctx), lib, i.status)
					end }))
				elseif lib.update and not lib.pin then
					table.insert(rows, Kit.button(L, { id = "p14-inspector-update", label = `Review update to r{lib.latest}`, icon = "refresh", kind = "primary", w = "100%", on_click = function()
						Libraries.review(src(ctx), lib, nil)
					end }))
				end
				return Kit.section(L, "Library", nil, rows)
			end, { w_full = true })
		end)({})
	end,
}
