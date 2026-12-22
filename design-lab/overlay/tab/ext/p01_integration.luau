--!strict
-- Lane 01: text contrast in the inspector, palette and context menu, and the
-- extension status for acceptance checks.
local ui = require("../pointer").ui
local A11y = require("../a11y")
local Ext = require("../parity_ext")

local function roots(ctx: any): { any }
	local r = ctx.source.roots
	return if r then (r:peek() or {}) else {}
end

local function canvas(ctx: any): string
	local c = ctx.L.board
	return if type(c) == "string" and string.sub(c, 1, 1) == "#" then string.sub(c, 1, 7) else "#ffffff"
end

local function chip(L: any, label: string, pass: boolean): Node
	return ui.row {
		h = 20, px = 7, rounded = 6, items = "center",
		bg = if pass then L.accent_soft else L.field_active or L.hover,
		ui.text { label, text_size = 11, weight = 600, color = if pass then L.accent_fg else L.danger },
	}
end

local function check_selection(ctx: any, ids: { string })
	local by = A11y.items(roots(ctx))
	local bad, n = {}, 0
	local pool = ids
	if #pool == 0 then
		pool = {}
		for id, it in by do
			if it.t == "text" then
				table.insert(pool, id)
			end
		end
	else
		-- a selected frame checks the text inside it
		local want = {}
		for _, id in ids do
			want[id] = true
		end
		pool = {}
		for id, it in by do
			local p, inside, guard = id, false, 0
			while p and p ~= "" and guard < 256 do
				if want[p] then
					inside = true
					break
				end
				p = by[p] and by[p].p
				guard += 1
			end
			if inside and it.t == "text" then
				table.insert(pool, id)
			end
		end
	end
	for _, id in pool do
		local c = A11y.check(by, id, canvas(ctx))
		if c and c.ratio then
			n += 1
			if not c.aa then
				table.insert(bad, id)
			end
		end
	end
	if n == 0 then
		ctx.toast("No text with solid colours to check")
	elseif #bad == 0 then
		ctx.toast(`All {n} text layers meet AA contrast`, nil, "success")
	else
		table.sort(bad)
		ctx.source.selection:set(bad)
		ctx.toast(`{#bad} of {n} text layers below AA contrast`, "They are selected", "danger")
	end
end

return {
	id = "01-integration",
	actions = function(ctx: any, add: any)
		add({ section = "Review", label = "Check text contrast", icon = "eye", run = function()
			check_selection(ctx, ctx.selection())
		end })
		add({ section = "Help", label = "Design Lab extensions", icon = "info", run = function()
			local names = {}
			for _, e in Ext.list() do
				table.insert(names, e.id)
			end
			local function show(svc: any?, why: string?)
				local errs = table.clone(Ext.errors)
				for _, e in (svc and svc.errors) or {} do
					table.insert(errs, e)
				end
				local service = if svc then `service {#(svc.extensions or {})}` else `service unavailable: {why or "no reply"}`
				ctx.toast(`{#names} editor extensions, {service}`,
					table.concat(names, ", ") .. (if #errs > 0 then `. {#errs} errors: {errs[1]}` else ""),
					if #errs > 0 or not svc then "danger" else "info")
			end
			local ok, zeron = pcall(function() return require("../../zeron")("design-lab") end)
			if not ok or not zeron.service then
				show(nil, "no service")
				return
			end
			zeron.service():call("parity_status", {}):after(function(res: any)
				show(res)
			end, function(err: any)
				show(nil, tostring(err))
			end)
		end })
	end,
	context_menu = function(ctx: any, ids: { string }, add: any)
		if #ids > 0 then
			add("Check text contrast", nil, function()
				check_selection(ctx, ids)
			end)
		end
	end,
	inspector = function(ctx: any, ids: { string }): Node?
		if #ids ~= 1 then
			return nil
		end
		local by = A11y.items(roots(ctx))
		local c = A11y.check(by, ids[1], canvas(ctx))
		if not c then
			return nil
		end
		local L, Kit = ctx.L, ctx.Kit
		if not c.ratio then
			return Kit.section(L, "Contrast", nil, { Kit.text(L, c.reason or "Unknown background", { color = L.pre }) })
		end
		return Kit.section(L, "Contrast", nil, {
			ui.row {
				id = "contrast-row", w_full = true, gap = 6, items = "center",
				Kit.text(L, A11y.format(c.ratio :: number), { size = 13, weight = 500, grow = 1 }),
				chip(L, "AA", c.aa == true),
				chip(L, "AAA", c.aaa == true),
			},
			Kit.text(L, if c.large then `Large text, {c.size} px` else `Body text, {c.size} px`, { color = L.pre }),
		})
	end,
}
