--!nonstrict
-- Lane 18: the Image section under Properties (remove or replace the
-- background, vectorize, restore the original, running edits), palette
-- rows and context menu rows for the same.
local ui = require("../pointer").ui
local Kit = require("../kit")
local Sheet = require("../imgedit_sheet")
local zeron = require("../../zeron")("design-lab")

local M = { id = "18-image-edit" }

local jobs_st = nil
local function jobs_state(): any
	if not jobs_st then
		jobs_st = ui.state("design-lab.imgedit.jobs", {})
	end
	return jobs_st
end

local FINAL = { completed = true, failed = true, cancelled = true, conflict = true, unknown = true }
local OPNAME = { cutout = "Background removal", replace = "Background replacement", vectorize = "Vectorize" }

-- The selected layers that show a stored picture: { id = key }.
local function image_layers(ctx: any, ids: { string }): ({ [string]: string }, number)
	local want = {}
	for _, id in ids do
		want[id] = true
	end
	local found, n = {}, 0
	local ok = pcall(function()
		for _, r in ctx.source.roots:peek() or {} do
			for _, it in r.nodes or {} do
				if want[it.id] and not found[it.id] then
					for _, p in it.fill or {} do
						if type(p) == "table" and type(p.src) == "string" and string.sub(p.src, 1, 4) == "img:" then
							found[it.id] = string.sub(p.src, 5)
						end
					end
					if found[it.id] then
						n += 1
					end
				end
			end
		end
	end)
	if not ok then
		return {}, 0
	end
	return found, n
end
M.image_layers = image_layers

local polling = false
local function poll(ctx: any)
	if polling then
		return
	end
	polling = true
	local function tick()
		local st = jobs_state()
		local list = st:peek()
		local open = {}
		for _, j in list do
			if not FINAL[j.status] and j.ticket then
				table.insert(open, j.ticket)
			end
		end
		if #open == 0 then
			polling = false
			return
		end
		zeron.service():call("imgedit_status", { tickets = open }):after(function(r: any)
			local by = {}
			for _, j in (type(r) == "table" and r.jobs) or {} do
				by[j.ticket] = j
			end
			local next_list = {}
			for _, j in st:peek() do
				local u = by[j.ticket]
				if u and u.status ~= j.status then
					if u.status == "failed" or u.status == "conflict" then
						ctx.toast(`{OPNAME[u.op] or "Image edit"} didn't finish`, u.error, "danger")
					elseif u.status == "completed" and u.warnings and u.warnings[1] then
						ctx.toast(OPNAME[u.op] or "Image edit", u.warnings[1])
					end
				end
				table.insert(next_list, u or j)
			end
			st:set(next_list)
			ui.after(600, tick)
		end, function()
			ui.after(1500, tick)
		end)
	end
	ui.after(400, tick)
end

-- (failed and conflicting edits stay listed, to retry or dismiss)
local function retryable(j: any): boolean
	return j.status == "failed" or j.status == "conflict"
end

local function track(ctx: any, jobs: { any }, drop: string?)
	local st = jobs_state()
	local list, seen = {}, {}
	for _, j in jobs do
		if j.ticket then
			seen[j.ticket] = j
		end
	end
	for _, j in st:peek() do
		if j.ticket ~= drop and (not FINAL[j.status] or retryable(j)) then
			table.insert(list, seen[j.ticket] or j)
			seen[j.ticket] = false
		end
	end
	for _, j in jobs do
		if j.ticket and seen[j.ticket] then
			table.insert(list, j)
		end
	end
	st:set(list)
	poll(ctx)
end
M.track = track

local function agent_text(did: string, j: any): string
	return table.concat({
		`Design Lab background replacement is waiting for a background image (did={did}, ticket={j.ticket}, layer={j.layer}).`,
		"Make one image of the new background only, matching the layer's aspect ratio. Use an image tool enabled in this chat only if I authorized it.",
		`Then call design_image_edit {"{"}action="background", ticket="{j.ticket}", base64{"}"}. Nothing else changes until you do. Background:`,
	}, "\n")
end

local function restore(ctx: any, ids: { string })
	zeron.service():call("imgedit_restore", { did = ctx.source.did, ids = ids }):after(function(r: any)
		if type(r) == "table" and r.error then
			ctx.toast("Nothing restored", r.error)
		end
	end, function(e: any)
		ctx.toast("Couldn't restore", tostring(e), "danger")
	end)
end

local function open_editor(ctx: any, op: string)
	local ids = ctx.selection()
	local _, n = image_layers(ctx, ids)
	if n == 0 then
		ctx.toast("Select an image layer first")
		return
	end
	Sheet.open_state():set(op)
end

local function Section(props: any): Node
	return ui.component(function(): Node
		local ctx, ids, L = props.ctx, props.ids, props.ctx.L
		local info = ui.use_state(nil :: any)
		local open = Sheet.open_state()
		local did = ctx.source.did
		local key = table.concat(ids, ",")
		local alive = true
		ui.effect(function()
			return function()
				alive = false
			end
		end)
		local function load()
			zeron.service():call("imgedit_info", { did = did, ids = ids }):after(function(r: any)
				if alive and type(r) == "table" and not r.error then
					info:set(r)
					local live = {}
					for _, j in r.jobs or {} do
						if not FINAL[j.status] then
							table.insert(live, j)
						end
					end
					if #live > 0 then
						track(ctx, live)
					end
				end
			end, function() end)
		end
		load()
		local function editable_ids(): { string }
			local out = {}
			local inf = info:peek()
			for _, l in (inf and inf.layers) or {} do
				if l.key and l.editable then
					table.insert(out, l.id)
				end
			end
			return out
		end
		local function button(op: string): Node
			local spec = Sheet.OPS[op]
			return Kit.button(L, { id = `imgedit-{op}`, label = spec.title, icon = spec.icon, grow = 1, on_click = function()
				if not info:peek() then
					return
				end
				if #editable_ids() == 0 then
					local why = nil
					for _, l in info:peek().layers or {} do
						why = why or l.why
					end
					ctx.toast("This image can't be edited here", why, "danger")
					return
				end
				open:set(op)
			end })
		end
		local anchor = ui.column {
			id = "imgedit-panel", w_full = true, gap = 6,
			ui.row { w_full = true, gap = 6, button("cutout"), button("replace") },
			ui.row { w_full = true, gap = 6, button("vectorize"),
				ui.presence(function(): string
					local inf = info:get()
					for _, l in (inf and inf.layers) or {} do
						if l.original or l.vector then
							return "restore"
						end
					end
					return ""
				end, function(v: string): Node
					if v == "" then
						return ui.div {}
					end
					return Kit.button(L, { id = "imgedit-restore", label = "Restore original", icon = "undo", grow = 1, on_click = function()
						restore(ctx, ids)
						ui.after(300, load)
					end })
				end, { grow = 1, basis = 0 }),
			},
			-- running edits for this design
			ui.presence(function(): string
				local parts = {}
				for _, j in jobs_state():get() do
					if j.did == did then
						table.insert(parts, `{j.ticket}:{j.status}:{j.progress or ""}`)
					end
				end
				return table.concat(parts, "|")
			end, function(_: string): Node
				local rows = { w_full = true, gap = 4 }
				for _, j in jobs_state():peek() do
					if j.did ~= did or (FINAL[j.status] and not retryable(j)) then
						continue
					end
					if retryable(j) then
						table.insert(rows, ui.row { w_full = true, gap = 6, items = "center", h = 28, px = 8, rounded = 8, bg = L.field,
							ui.div { color = L.danger, Kit.icon("alert", 13) },
							ui.text { `{OPNAME[j.op] or "Edit"}  {j.error or "Didn't finish"}`, text_size = 12, color = L.fg, grow = 1, truncate = true, min_w = 0 },
							Kit.icon_btn(L, { icon = "refresh", label = "Retry on the current image", on_click = function()
								zeron.service():call("imgedit_retry", { ticket = j.ticket }):after(function(r: any)
									if type(r) == "table" and r.error and not r.ticket then
										ctx.toast("Couldn't retry", r.error, "danger")
										return
									end
									track(ctx, { r }, j.ticket)
								end, function(e: any)
									ctx.toast("Couldn't retry", tostring(e), "danger")
								end)
							end }),
							Kit.icon_btn(L, { icon = "x", label = "Dismiss", on_click = function()
								track(ctx, {}, j.ticket)
							end }),
						})
						continue
					end
					local text = j.progress or (if j.status == "queued" then "Waiting" elseif j.status == "needs_agent" then "Needs a background" else "Working")
					local row = ui.row { w_full = true, gap = 6, items = "center", h = 28, px = 8, rounded = 8, bg = L.field,
						ui.div { color = L.muted, Kit.icon(if j.status == "needs_agent" then "message" else "loader", 13) },
						ui.text { `{OPNAME[j.op] or "Edit"}  {text}`, text_size = 12, color = L.fg, grow = 1, truncate = true, min_w = 0 },
					}
					if j.status == "needs_agent" then
						table.insert(row, Kit.icon_btn(L, { icon = "message", label = "Ask the agent for this background", on_click = function()
							zeron.compose(agent_text(did, j))
						end }))
					end
					table.insert(row, Kit.icon_btn(L, { icon = "x", label = "Cancel this edit", on_click = function()
						zeron.service():call("imgedit_cancel", { ticket = j.ticket }):after(function(r: any)
							track(ctx, { r })
						end, function() end)
					end }))
					table.insert(rows, row)
				end
				return ui.column(rows)
			end, { w_full = true }),
		}
		-- (the popover's own open flag follows the window's editor state both ways)
		local shown = ui.use_state(open:peek() ~= "")
		ui.effect(function()
			local want = open:get() ~= ""
			if shown:peek() ~= want then
				shown:set(want)
			end
		end)
		ui.effect(function()
			if not shown:get() and open:peek() ~= "" then
				open:set("")
			end
		end)
		local pop = ui.popover {
			open = shown,
			autofocus = false,
			focus_home = true,
			label = "Image editor",
			placement = { side = "left", align = "start", offset = 18 },
			anchor = anchor,
			w = 420, p = 0, rounded = 12, bg = L.pop, border = 1, border_color = L.border, shadow = L.pop_shadow,
			build = function(): Node
				local op = open:peek()
				if not Sheet.OPS[op] or not info:peek() then
					return ui.div {}
				end
				return Sheet.Sheet({
					ctx = ctx, did = did, op = op, ids = editable_ids(), info = info:peek(),
					on_jobs = function(list: { any })
						track(ctx, list)
						ui.after(400, load)
					end,
					close = function()
						open:set("")
					end,
				})
			end,
		}
		local _ = key
		return ctx.Kit.section(L, "Image", nil, { pop })
	end)({})
end

function M.inspector(ctx: any, ids: { string }): Node?
	if #ids == 0 then
		return nil
	end
	local _, n = image_layers(ctx, ids)
	if n == 0 then
		return nil
	end
	return Section({ ctx = ctx, ids = table.clone(ids) })
end

function M.actions(ctx: any, add: any)
	local function why(): string?
		local _, n = image_layers(ctx, ctx.selection())
		return if n == 0 then "Select an image layer" else nil
	end
	add({ section = "Paint", label = "Remove background", icon = "sparkles", why = why, run = function()
		open_editor(ctx, "cutout")
	end })
	add({ section = "Paint", label = "Replace background", icon = "swap", why = why, run = function()
		open_editor(ctx, "replace")
	end })
	add({ section = "Paint", label = "Vectorize image", icon = "pen", why = why, run = function()
		open_editor(ctx, "vectorize")
	end })
	add({ section = "Paint", label = "Remove background now", icon = "sparkles", why = why, run = function()
		local found = image_layers(ctx, ctx.selection())
		local ids = {}
		for id in found do
			table.insert(ids, id)
		end
		zeron.service():call("imgedit_apply", { did = ctx.source.did, ids = ids, op = "cutout", params = {} }):after(function(r: any)
			track(ctx, (type(r) == "table" and r.jobs) or {})
		end, function(e: any)
			ctx.toast("Background removal didn't start", tostring(e), "danger")
		end)
	end })
	add({ section = "Paint", label = "Restore original image", icon = "undo", why = function(): string?
		return if #ctx.selection() == 0 then "Select a layer" else nil
	end, run = function()
		restore(ctx, ctx.selection())
	end })
end

function M.context_menu(ctx: any, ids: { string }, add: any, sep: any)
	if #ids == 0 then
		return
	end
	local _, n = image_layers(ctx, ids)
	if n > 0 then
		sep()
		add("Remove background", nil, function()
			open_editor(ctx, "cutout")
		end)
		add("Replace background", nil, function()
			open_editor(ctx, "replace")
		end)
		add("Vectorize image", nil, function()
			open_editor(ctx, "vectorize")
		end)
	end
	add("Restore original image", nil, function()
		restore(ctx, ids)
	end)
end

return M
