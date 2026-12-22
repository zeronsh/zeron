--!nonstrict
-- Lane 27 (feedback, audit 200–205): palette rows, context menu rows and an
-- inspector section for comments and feedback revisions. The board's
-- controller is tab/thread_panel.luau (one per open Design).
local ui = require("../pointer").ui
local Panel = require("../thread_panel")

local function board(ctx: any): any?
	local did = ctx.source and ctx.source.did
	return if type(did) == "string" then Panel.by_did[did] else nil
end

local function threads(ctx: any): { any }
	local s = ctx.source
	return if s and s.comments then s.comments:peek() or {} else {}
end

local function open_ids(ctx: any): { string }
	local out = {}
	for _, t in threads(ctx) do
		if not t.resolved then
			table.insert(out, t.id)
		end
	end
	return out
end

-- open threads on these layers (or inside them, or on these Screens)
local function on_layers(ctx: any, ids: { string }): { string }
	local want = {}
	for _, id in ids do
		want[id] = true
	end
	local api = ctx.api()
	local ix = api and api.index and api.index:peek()
	local out = {}
	for _, t in threads(ctx) do
		if not t.resolved then
			local hit = want[t.screen] or (t.node and want[t.node])
			if not hit and t.node and ix and ix.by then
				-- (inside a selected layer: walk up the index's parents)
				local n = ix.by[t.node]
				local guard = 0
				while n and not hit and guard < 64 do
					local pid = n.parent
					if pid == "" then
						pid = nil
					end
					hit = pid ~= nil and want[pid] == true
					n = pid and ix.by[pid]
					guard += 1
				end
			end
			if hit then
				table.insert(out, t.id)
			end
		end
	end
	return out
end

local function revision_of(ctx: any, ids: { string }): any?
	local fb = board(ctx)
	if not fb or #ids ~= 1 then
		return nil
	end
	for _, r in fb.state:peek().revisions or {} do
		if r.copy == ids[1] or r.screen == ids[1] then
			return r
		end
	end
	return nil
end

return {
	id = "27-feedback",
	actions = function(ctx: any, add: any)
		local function need_board(): string?
			return if board(ctx) then nil else "Comments aren't available here"
		end
		add({ section = "Review", label = "Apply open comments with AI", icon = "sparkles",
			why = function(): string?
				return need_board() or (if #open_ids(ctx) == 0 then "No open comments" else nil)
			end,
			run = function()
				board(ctx).apply(nil, "direct")
			end })
		add({ section = "Review", label = "Apply open comments with AI on copies", icon = "copy",
			why = function(): string?
				return need_board() or (if #open_ids(ctx) == 0 then "No open comments" else nil)
			end,
			run = function()
				board(ctx).apply(nil, "copies")
			end })
		add({ section = "Review", label = "Apply comments on selection with AI", icon = "sparkles",
			why = function(): string?
				return need_board() or (if #on_layers(ctx, ctx.selection()) == 0 then "No open comments on the selection" else nil)
			end,
			run = function()
				board(ctx).apply(on_layers(ctx, ctx.selection()), nil)
			end })
		add({ section = "Review", label = "Resolve all comments", icon = "check",
			why = function(): string?
				return need_board() or (if #open_ids(ctx) == 0 then "No open comments" else nil)
			end,
			run = function()
				board(ctx).bulk("resolve", nil)
			end })
		add({ section = "Review", label = "Reopen all comments", icon = "undo",
			why = need_board,
			run = function()
				board(ctx).bulk("reopen", nil)
			end })
		add({ section = "Review", label = "Mark all comments read", icon = "message",
			why = need_board,
			run = function()
				board(ctx).seen(nil)
			end })
		add({ section = "Review", label = "Show or hide comment markers", icon = "eye",
			why = need_board,
			run = function()
				board(ctx).toggle_markers()
			end })
		add({ section = "Review", label = "Refresh comments", icon = "refresh",
			why = need_board,
			run = function()
				board(ctx).load()
			end })
		local fb = board(ctx)
		for _, r in (if fb then fb.state:peek().revisions or {} else {}) do
			add({ section = "Review", label = `Accept all changes from {tostring(r.copyName or "revision")}`, icon = "check",
				why = function(): string?
					return if #(r.changes or {}) == 0 then "No changes" else nil
				end,
				run = function()
					board(ctx).accept(r, true)
				end })
			add({ section = "Review", label = `Discard {tostring(r.copyName or "revision")}`, icon = "trash",
				run = function()
					board(ctx).close(r, true)
				end })
		end
	end,
	context_menu = function(ctx: any, ids: { string }, add: any, sep: any)
		local fb = board(ctx)
		if not fb or #ids == 0 then
			return
		end
		local on = on_layers(ctx, ids)
		if #on > 0 then
			add(if #on == 1 then "Apply comment with AI" else `Apply {#on} comments with AI`, nil, function()
				fb.apply(on, nil)
			end)
		end
		local r = revision_of(ctx, ids)
		if r and r.copy == ids[1] and #(r.changes or {}) > 0 then
			add(`Accept all {#r.changes} feedback changes`, nil, function()
				fb.accept(r, true)
			end)
		end
	end,
	inspector = function(ctx: any, ids: { string }): Node?
		local fb = board(ctx)
		if not fb then
			return nil
		end
		local r = revision_of(ctx, ids)
		local L, Kit = ctx.L, ctx.Kit
		if r and r.copy == ids[1] then
			local n = #(r.changes or {})
			return Kit.section(L, "Feedback revision", nil, {
				ui.column {
					id = "feedback-inspector", w_full = true, gap = 6,
					ui.text { if n == 1 then "1 change from the original" else `{n} changes from the original`, text_size = 12, color = L.fg, font = ctx.Look.UI, truncate = true, w_full = true, min_w = 0 },
					ui.row {
						w_full = true, gap = 6,
						Kit.button(L, { id = "feedback-inspector-accept", label = "Accept all", kind = "primary", grow = 1, h = 26, disabled = n == 0, on_click = function()
							fb.accept(r, true)
						end }),
						Kit.icon_btn(L, { id = "feedback-inspector-original", label = "Show original", icon = "target", on_click = function()
							fb.show(r.screen)
						end }),
						Kit.icon_btn(L, { id = "feedback-inspector-discard", label = "Discard copy", icon = "trash", on_click = function()
							fb.close(r, true)
						end }),
					},
				},
			})
		end
		local on = on_layers(ctx, ids)
		if #on == 0 then
			return nil
		end
		return Kit.section(L, "Comments", nil, {
			ui.row {
				id = "feedback-inspector-comments", w_full = true, gap = 6, items = "center",
				ui.text { if #on == 1 then "1 open" else `{#on} open`, text_size = 12, color = L.fg, font = ctx.Look.UI, grow = 1 },
				Kit.button(L, { id = "feedback-inspector-apply", label = "Apply", icon = "sparkles", h = 26, on_click = function()
					fb.apply(on, nil)
				end }),
			},
		})
	end,
}
