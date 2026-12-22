--!nonstrict
-- Lane 24 (agent workspace): palette rows, context menu rows and a frame
-- inspector section for agent runs (reports/CONTRACT-01.md §3).
local P = require("../agent_presence")
local Runs = P.Runs

local function did_of(ctx: any): string?
	return ctx.source and ctx.source.did
end

local function toast(ctx: any): (string, string?) -> ()
	return function(t: string, b: string?)
		if ctx.toast then
			ctx.toast(t, b, "danger")
		end
	end
end

local function open_desk(did: string)
	P.put(P.open, did, true)
	P.load(did)
	P.refresh_chips(did)
end

local function attach(ctx: any, ids: { string })
	local did = did_of(ctx)
	if not did then
		return
	end
	P.add_layers(did, ids, nil, function(n: number)
		if ctx.toast then
			ctx.toast(if n > 0 then `{n} added to agent context` else "Nothing added", if n > 0 then nil else "At most 12 chips")
		end
	end)
end

local function workers(did: string): { any }
	local d = (P.data:peek() or {})[did]
	local out = {}
	for _, r in (d and d.runs or {}) do
		for _, w in r.workers do
			table.insert(out, { run = r, w = w })
		end
	end
	return out
end

-- The worker that leases `id` (a root), or nil.
local function holder(did: string, id: string): any?
	local d = (P.data:get() or {})[did]
	if not d then
		return nil
	end
	for _, r in d.runs or {} do
		for _, w in r.workers do
			for _, f in w.scope or {} do
				if f == id then
					return { run = r, w = w }
				end
			end
		end
	end
	return nil
end

return {
	id = "24-agent-workspace",
	actions = function(ctx: any, add: any)
		local did = did_of(ctx)
		if not did then
			return
		end
		P.load(did)
		add({ section = "Agent", label = "Agent runs", icon = "sparkles", run = function()
			if (P.open:peek() or {})[did] then
				P.put(P.open, did, false)
			else
				open_desk(did)
			end
		end })
		add({ section = "Agent", label = "Add selection to agent context", icon = "plus",
			why = function(): string?
				return if #ctx.selection() == 0 then "Nothing selected" else nil
			end,
			run = function()
				attach(ctx, ctx.selection())
			end })
		add({ section = "Agent", label = "Clear agent context", icon = "x",
			why = function(): string?
				return if #P.chips_of(did) == 0 then "No context attached" else nil
			end,
			run = function()
				P.put(P.chips, did, {})
			end })
		add({ section = "Agent", label = if P.prefs(did).cursors then "Hide agent cursors" else "Show agent cursors", icon = "click", run = function()
			P.set_prefs(did, { cursors = not P.prefs(did).cursors })
		end })
		local followed = (P.follow:peek() or {})[did]
		if followed then
			add({ section = "Agent", label = "Stop following agent", icon = "eye", run = function()
				P.put(P.follow, did, nil)
			end })
		end
		for _, it in workers(did) do
			local w = it.w
			if w.chat and Runs.ACTIVE[w.state] and w.chat ~= followed then
				add({ section = "Agent", label = `Follow {w.name}`, icon = "play", run = function()
					P.put(P.follow, did, w.chat)
				end })
			end
		end
		local d = (P.data:peek() or {})[did]
		if d and d.undo then
			add({ section = "Agent", label = "Undo " .. string.lower(d.undo), icon = "undo", run = function()
				P.call("agent_runs_undo", { did = did }, nil, toast(ctx))
			end })
		end
		for _, r in (d and d.runs or {}) do
			if r.state == "working" or r.state == "starting" then
				add({ section = "Agent", label = `Take back frames of agent run {r.id}`, icon = "x", run = function()
					P.call("agent_runs_revoke", { did = did, run = r.id }, nil, toast(ctx))
				end })
			end
		end
	end,
	context_menu = function(ctx: any, ids: { string }, add: any, sep: any)
		local did = did_of(ctx)
		if not did then
			return
		end
		if #ids > 0 then
			add("Add to agent context", nil, function()
				attach(ctx, ids)
			end)
		end
		add("Agent runs", nil, function()
			open_desk(did)
		end)
	end,
	inspector = function(ctx: any, ids: { string }): any
		local did = did_of(ctx)
		if not did or #ids ~= 1 then
			return nil
		end
		local h = holder(did, ids[1])
		if not h then
			return nil
		end
		local L, Kit, ui = ctx.L, ctx.Kit, require("../pointer").ui
		local w, r = h.w, h.run
		local status = require("../agent_desk").STATE_LABEL[w.state] or w.state
		local progress = if w.total and w.total > 0 then `{w.done or 0} of {w.total}` else ""
		local body = {
			ui.row { id = "lab-agent-inspector", w_full = true, gap = 6, items = "center", h = 28,
				ui.div { w = 8, h = 8, rounded = 4, bg = w.color, shrink = 0 },
				ui.text { w.name, literal = true, text_size = 12, weight = 600, color = L.fg, truncate = true, min_w = 0, grow = 1 },
				ui.text { status, literal = true, text_size = 12, color = L.muted or L.fg, shrink = 0 },
			},
			ui.row { w_full = true, gap = 6, items = "center", h = 24,
				ui.text { Runs.short_model(w.model), literal = true, text_size = 12, color = L.muted or L.fg, truncate = true, min_w = 0, grow = 1 },
				ui.text { progress, literal = true, text_size = 12, color = L.muted or L.fg, shrink = 0 },
			},
			ui.row { w_full = true, gap = 4, items = "center",
				Kit.button(L, { label = "Agent runs", icon = "sparkles", h = 26, on_click = function()
					open_desk(did)
				end }),
				if Runs.ACTIVE[w.state] then Kit.button(L, { label = "Take back", icon = "x", h = 26, kind = "ghost", on_click = function()
					P.call("agent_runs_revoke", { did = did, run = r.id, worker = w.id }, nil, toast(ctx))
				end }) else ui.div { w = 0 },
			},
		}
		return Kit.section(L, "Agent", nil, body)
	end,
}
