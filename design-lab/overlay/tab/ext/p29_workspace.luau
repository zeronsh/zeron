--!nonstrict
local SavedNames = require("../../engine/saved_names")
-- Lane 29 editor extension: the workspace's edit lease, who is here, what
-- changed, snapshots, recovery of unsaved changes and browser handoff.
-- An inspector section (nothing selected, or whenever editing is not
-- here) and palette rows under Review, so all of it is keyboard reachable.
local ui = require("../pointer").ui
local Lease = require("../workspace_lease")

local M = { id = "29-web-workspace" }

local function ago(at: number?): string
	if type(at) ~= "number" then
		return ""
	end
	local s = math.max(0, os.time() - at)
	if s < 60 then
		return "now"
	elseif s < 3600 then
		return `{math.floor(s / 60)}m`
	elseif s < 86400 then
		return `{math.floor(s / 3600)}h`
	end
	return `{math.floor(s / 86400)}d`
end

local function st(ctx: any): any
	local did = ctx.source and ctx.source.did
	if type(did) ~= "string" then
		return nil, nil
	end
	return Lease.state(did):get(), did
end

local function peek(ctx: any): (any, string?)
	local did = ctx.source and ctx.source.did
	if type(did) ~= "string" then
		return nil, nil
	end
	return Lease.state(did):peek(), did
end

-- The lease in words and the one action it allows.
function M.status(s: any): (string, string, string?, string?)
	local l = s and s.lease
	if type(l) ~= "table" then
		return "loader", "Checking editing", nil, nil
	end
	if l.held then
		return SavedNames.SCRIPT_GLOBAL, "Editing here", nil, nil
	end
	if l.holder then
		local who = l.holder.name or "Someone"
		local text = if l.holder.sameUser and l.holder.kind == "window" then "Editing in another window" else `{who} is editing`
		if l.holder.idle then
			text ..= ", idle"
		end
		if l.canTakeOver then
			return "lock", text, "Take over", "takeover"
		end
		return "lock", text, nil, nil
	end
	if l.claimable then
		return "lock", "View only", "Edit here", "claim"
	end
	return "lock", "View only", nil, nil
end

local function import(ctx: any, did: string)
	ui.open_files({ title = "Import browser changes (.zhandoff)" }):after(function(files)
		if not files or not files[1] then
			return
		end
		ui.read_file(files[1]):after(function(text)
			Lease.import_handoff(did, text)
		end, function(err)
			ctx.toast("Could not read the file", tostring(err), "danger")
		end)
	end, function(err)
		ctx.toast("Could not open the file", tostring(err), "danger")
	end)
end

local function copy_address(ctx: any, s: any)
	local w = s and s.web
	if type(w) ~= "table" or type(w.url) ~= "string" then
		ctx.toast("No browser address yet", "Start the review server and share an edit invite", "danger")
		return
	end
	if pcall(ui.clipboard.write, w.url) then
		ctx.toast("Browser address copied")
	end
end

function M.actions(ctx: any, add: any)
	local function did(): string?
		return ctx.source and ctx.source.did
	end
	local function stash(): string?
		local s = peek(ctx)
		return if s and s.stash then nil else "No unsaved changes"
	end
	add({ section = "Review", label = "Take over editing", icon = "pencil", why = function(): string?
		local s = peek(ctx)
		local l = s and s.lease
		if not l then
			return "Checking editing"
		end
		if l.held then
			return "You are editing"
		end
		return if l.canTakeOver or l.claimable then nil else "Only the owner can take over"
	end, run = function()
		local s, d = peek(ctx)
		if d then
			Lease.claim(d, not (s.lease and s.lease.claimable))
		end
	end })
	add({ section = "Review", label = "Stop editing here", icon = "lock", why = function(): string?
		local s = peek(ctx)
		return if s and s.lease and s.lease.held then nil else "You are not editing"
	end, run = function()
		local d = did()
		if d then
			Lease.release(d)
		end
	end })
	add({ section = "Review", label = "Save workspace snapshot", icon = "history", run = function()
		local d = did()
		if d then
			Lease.snapshot(d)
		end
	end })
	add({ section = "Review", label = "Open latest snapshot as copy", icon = "copy", why = function(): string?
		local s = peek(ctx)
		return if s and s.snapshots and s.snapshots[1] then nil else "No snapshots"
	end, run = function()
		local s, d = peek(ctx)
		if d and s.snapshots[1] then
			Lease.restore(d, s.snapshots[1].n, true)
		end
	end })
	add({ section = "Review", label = "Apply unsaved changes again", icon = "refresh", why = stash, run = function()
		local d = did()
		if d then
			Lease.recover(d, "retry")
		end
	end })
	add({ section = "Review", label = "Save unsaved changes as copy", icon = "copy", why = stash, run = function()
		local d = did()
		if d then
			Lease.recover(d, "copy")
		end
	end })
	add({ section = "Review", label = "Discard unsaved changes", icon = "trash", why = stash, run = function()
		local d = did()
		if d then
			Lease.recover(d, "discard")
		end
	end })
	add({ section = "Review", label = "Import browser changes…", icon = "download", run = function()
		local d = did()
		if d then
			import(ctx, d)
		end
	end })
	add({ section = "Review", label = "Copy browser workspace address", icon = "link", why = function(): string?
		local s = peek(ctx)
		return if s and s.web and s.web.url then nil else "Share an edit invite first"
	end, run = function()
		copy_address(ctx, (peek(ctx)))
	end })
end

local function chip(ctx: any, icon: string, text: string, strong: boolean?): any
	local L = ctx.L
	return ui.row {
		h = 24, px = 8, gap = 5, rounded = 999, items = "center", shrink = 0, max_w = 220,
		bg = if strong then L.tab_on else L.field,
		ui.div { color = if strong then L.fg else L.faint, ctx.Kit.icon(icon, 12) },
		ui.text { text, text_size = 12, color = L.fg, font = ctx.Look.UI, truncate = true, min_w = 0 },
	}
end

local KIND_ICON = { window = "frame", web = "link", agent = "sparkles" }

function M.inspector(ctx: any, ids: { string }): any
	local s, did = st(ctx)
	if not s or not did then
		return nil
	end
	local L, Kit, Look = ctx.L, ctx.Kit, ctx.Look
	local icon, text, action, mode = M.status(s)
	local busy = s.lease and not s.lease.held
	-- With a selection, only what needs attention.
	if #ids > 0 and not busy and not s.stash and not s.lost then
		return nil
	end
	local body = {}
	table.insert(body, ui.row {
		id = "ws29-lease", w_full = true, h = 28, gap = 6, items = "center",
		ui.div { color = if busy then L.danger else L.fg, Kit.icon(icon, 14) },
		ui.text { text, text_size = 13, color = L.fg, font = Look.UI, truncate = true, min_w = 0, grow = 1 },
		if action then Kit.button(L, { id = "ws29-claim", label = action, h = 24, on_click = function()
			Lease.claim(did, mode == "takeover")
		end }) else ui.div {},
	})
	if s.stash or s.lost then
		local n = s.stash and s.stash.count or 0
		local words = if n > 0 then (if n == 1 then "1 change not saved" else `{n} changes not saved`) else "Editing moved"
		if s.lost and s.lost.by then
			words ..= `, {s.lost.by} took over`
		end
		table.insert(body, ui.text { id = "ws29-recovery", words, text_size = 12, color = L.danger, font = Look.UI, truncate = true, min_w = 0 })
		if n > 0 then
			table.insert(body, ui.row {
				w_full = true, gap = 6, items = "center", mt = 4,
				Kit.button(L, { id = "ws29-retry", label = "Apply again", grow = 1, h = 26, on_click = function()
					Lease.recover(did, "retry")
				end }),
				Kit.button(L, { id = "ws29-copy", label = "Save as copy", grow = 1, h = 26, on_click = function()
					Lease.recover(did, "copy")
				end }),
				Kit.icon_btn(L, { id = "ws29-discard", icon = "trash", label = "Discard unsaved changes", color = L.danger, on_click = function()
					Lease.recover(did, "discard")
				end }),
			})
		end
	end
	local others = {}
	for _, p in s.here or {} do
		if p.session ~= Lease.SESSION then
			table.insert(others, p)
		end
	end
	if #others > 0 then
		local row: any = { id = "ws29-here", w_full = true, gap = 4, wrap = true, items = "center", mt = 6 }
		for i, p in others do
			if i > 6 then
				table.insert(row, chip(ctx, "plus", `{#others - 6}`))
				break
			end
			table.insert(row, chip(ctx, if p.editing then SavedNames.SCRIPT_GLOBAL else (KIND_ICON[p.kind] or "eye"), p.name or "Someone", p.editing))
		end
		table.insert(body, ui.row(row))
	end
	if #ids == 0 then
		local feed = s.feed or {}
		if #feed > 0 then
			local col: any = { id = "ws29-activity", w_full = true, gap = 2, mt = 8 }
			for i = #feed, math.max(1, #feed - 3), -1 do
				local e = feed[i]
				table.insert(col, ui.row {
					w_full = true, h = 22, gap = 6, items = "center",
					ui.text { e.who or "Someone", text_size = 12, weight = 600, color = L.fg, font = Look.UI, truncate = true, min_w = 0, shrink = 0, max_w = 100 },
					ui.text { e.label or "Edit", text_size = 12, color = L.faint, font = Look.UI, truncate = true, min_w = 0, grow = 1 },
					ui.text { ago(e.at), text_size = 12, color = L.faint, font = Look.UI, shrink = 0 },
				})
			end
			table.insert(body, ui.column(col))
		end
		local snaps = s.snapshots or {}
		if #snaps > 0 then
			local col: any = { id = "ws29-snapshots", w_full = true, gap = 2, mt = 8 }
			for i = 1, math.min(3, #snaps) do
				local sn = snaps[i]
				table.insert(col, ui.row {
					w_full = true, h = 26, gap = 4, items = "center",
					ui.div { color = L.faint, Kit.icon("history", 12) },
					ui.text { sn.label, text_size = 12, color = L.fg, font = Look.UI, truncate = true, min_w = 0, grow = 1 },
					ui.text { ago(sn.at), text_size = 12, color = L.faint, font = Look.UI, shrink = 0 },
					Kit.icon_btn(L, { icon = "undo", label = `Restore {sn.label}`, on_click = function()
						Lease.restore(did, sn.n, false)
					end }),
					Kit.icon_btn(L, { icon = "copy", label = `Open {sn.label} as copy`, on_click = function()
						Lease.restore(did, sn.n, true)
					end }),
				})
			end
			table.insert(body, ui.column(col))
		end
	end
	local actions = {
		Kit.icon_btn(L, { id = "ws29-snapshot", icon = "history", label = "Save workspace snapshot", on_click = function()
			Lease.snapshot(did)
		end }),
		Kit.icon_btn(L, { id = "ws29-import", icon = "download", label = "Import browser changes", on_click = function()
			import(ctx, did)
		end }),
	}
	if s.web and s.web.url then
		table.insert(actions, Kit.icon_btn(L, { id = "ws29-address", icon = "link", label = "Copy browser workspace address", on_click = function()
			copy_address(ctx, s)
		end }))
	end
	return ui.column {
		id = "ws29-workspace", w_full = true,
		Kit.section(L, "Workspace", actions, body),
	}
end

return M
