--!nonstrict
-- Generation in the Inspector: for one selected layer, pick Image, SVG or
-- Stock, the model or source that will run (shown before anything is sent),
-- the brief, linked variants and references, then follow the layer's queue:
-- cancel, retry, iterate, use a kept result, restore the previous fill,
-- discard. The service side is engine/generation.luau (call "generation").
local ui = require("../pointer").ui
local zeron = require("../../zeron")("design-lab")

local M = { id = "17-generation" }

-- Per window: the brief being written for a layer survives the panel's rebuilds.
local drafts: { [string]: any } = {}
local function draft_of(did: string, layer: string): any
	local k = did .. "/" .. layer
	local d = drafts[k]
	if not d then
		d = { prompt = "", kind = "image", variants = 1, refs = true }
		drafts[k] = d
	end
	return d
end

local STATUS = {
	queued = { "Queued", "clock" },
	generating = { "Generating", "loader" },
	applying = { "Applying", "loader" },
	needs_agent = { "Waiting for agent", "message" },
	completed = { "Done", "check" },
	failed = { "Failed", "alert" },
	conflict = { "Kept aside", "alert" },
	cancelled = { "Cancelled", "x" },
}
local ACTIVE = { queued = true, generating = true, applying = true, needs_agent = true }
M.STATUS = STATUS

local function service()
	return zeron.service()
end

local function call(args: any, done: ((any) -> ())?, ctx: any?)
	service():call("generation", args, { timeout = 30 }):after(function(r: any)
		if type(r) == "table" and r.error then
			if ctx then ctx.toast("Generation", tostring(r.error), "danger") end
			return
		end
		if done then done(r) end
	end, function(err: any)
		if ctx then ctx.toast("Generation", tostring(err), "danger") end
	end)
end

-- The words for a job's state, without symbols typed as text.
function M.describe(job: any): string
	local s = STATUS[job.status]
	local label = if s then s[1] else tostring(job.status)
	if job.status == "completed" then
		label = if job.restored then "Restored" elseif job.variantAdded then "Version added" elseif job.applied then "Applied" else "Done"
	end
	return label
end

-- Where it ran and which of a run's variants it is (the row under the state).
function M.origin(job: any): string
	local who = job.providerLabel or job.provider or ""
	if job.of and job.of > 1 then
		return if who ~= "" then `{who}, variant {job.variant} of {job.of}` else `Variant {job.variant} of {job.of}`
	end
	return who
end

-- The route a request will take, said before it is sent.
function M.route_text(p: any?, kind: string): string
	if not p then
		return if kind == "stock" then "No stock source set up" else "Nothing set up"
	end
	if p.route == "agent" then
		return if kind == "svg" then "The chat agent writes the SVG" else "Hands off to the chat agent"
	end
	-- (the picker right above names the model)
	return if kind == "stock" then "Searches only this source, on request" else "Runs on this computer"
end

-- The chat draft for a request the agent fulfils.
function M.handoff(did: string, name: string?, job: any): string
	local tool = if job.kind == "svg" then
		`design_svg \{did="{did}", target="{job.layer}", expectedVersion, svg\}`
		else `design_media \{did="{did}", target="{job.layer}", expectedVersion, base64\}`
	local lines = {
		`Design Lab generation job {job.id} for layer {job.layer} in {name or "the design"} (did={did}).`,
		`Call design_state with did={did} first and use design.version as expectedVersion.`,
		if job.kind == "svg" then "Write original SVG markup for this brief and place it with " .. tool .. "."
			else "Use an image tool enabled in this chat that I authorized, then apply the PNG with " .. tool .. ". If none is available, ask me for a local image.",
		"The job completes when the layer receives it. Do not send anything to the file format or another provider I have not approved.",
	}
	if job.direction then table.insert(lines, "Art direction: " .. job.direction) end
	table.insert(lines, "Brief: " .. job.prompt)
	return table.concat(lines, "\n")
end

-- What the section shows, as one string: statuses, results, references,
-- art direction, providers, choices and the credit.
function M.signature(r: any): string
	local parts = {}
	for _, j in (r and r.jobs or {}) do
		table.insert(parts, table.concat({ j.id, tostring(j.status), tostring(j.applied), tostring(j.restored),
			tostring(j.variantAdded), tostring(j.error), tostring(j.note), tostring(j.hasPendingSvg), tostring(j.result ~= nil) }, ":"))
	end
	for _, ref in (r and r.references or {}) do table.insert(parts, ref.key .. tostring(ref.on)) end
	table.insert(parts, tostring(r and r.direction))
	for _, kind in { "image", "svg", "stock" } do
		for _, p in (r and r.providers and r.providers[kind] or {}) do
			table.insert(parts, p.id .. tostring(p.label) .. tostring(p.hint) .. tostring(p.references))
		end
		table.insert(parts, tostring(r and r.selected and r.selected[kind]))
	end
	local l = r and r.layer
	table.insert(parts, if l then tostring(l.type) .. tostring(l.image) else "")
	local c = r and r.credit
	table.insert(parts, if c then tostring(c.photographer) .. tostring(c.license) else "")
	return table.concat(parts, "|")
end

local function selected_provider(data: any, kind: string): any?
	local list = data and data.providers and data.providers[kind] or {}
	local want = data and data.selected and data.selected[kind]
	for _, p in list do
		if p.id == want then return p end
	end
	return list[1]
end
M.selected_provider = selected_provider

local function section(ctx: any, did: string, layer: string): any
	local L, Kit = ctx.L, ctx.Kit
	return ui.component(function(): any
		local data = ui.use_state(nil :: any)
		local nonce = ui.use_state(0)
		local alive = true
		local draft = draft_of(did, layer)
		-- Rebuilt only when something shown changed, so a poll never resets a
		-- field being typed in.
		local shown_sig = ""
		local function load()
			call({ action = "list", did = did, layer = layer }, function(r: any)
				if not alive then return end
				local sig = M.signature(r)
				if sig ~= shown_sig then
					shown_sig = sig
					data:set(r)
				end
			end)
		end
		load()
		local off: any = nil
		pcall(function()
			off = service():on("generation", function(e: any)
				if alive and type(e) == "table" and (e.did == nil or e.did == did) and (e.layer == nil or e.layer == layer) then
					load()
				end
			end)
		end)
		-- While something is queued or generating, follow it.
		local function tick()
			if not alive then return end
			local d = data:peek()
			local busy = false
			for _, j in (d and d.jobs or {}) do
				if j.status == "queued" or j.status == "generating" or j.status == "applying" then busy = true end
			end
			if busy then load() end
			ui.after(1500, tick)
		end
		ui.after(1500, tick)
		ui.on_cleanup(function()
			alive = false
			if type(off) == "function" then pcall(off) elseif type(off) == "table" and off.off then pcall(off.off, off) end
		end)
		local function bump() nonce:set(nonce:peek() + 1) end

		return ui.presence(function(): string
			local d = data:get()
			return tostring(nonce:get()) .. "|" .. (if d then tostring(d) else "none")
		end, function(): any
			local d = data:peek()
			if not d then
				return Kit.section(L, "Generate", nil, { Kit.text(L, "Loading", { color = L.faint }) })
			end
			local kind = draft.kind
			if kind == "stock" and #(d.providers.stock or {}) == 0 then kind = "image" end
			if kind == "svg" and d.layer and d.layer.type ~= "frame" then kind = "image" end
			local p = selected_provider(d, kind)
			local body = {}
			local kinds = { { value = "image", label = "Image" } }
			if not d.layer or d.layer.type == "frame" then table.insert(kinds, { value = "svg", label = "SVG" }) end
			if #(d.providers.stock or {}) > 0 then table.insert(kinds, { value = "stock", label = "Stock" }) end
			if #kinds > 1 then
				table.insert(body, ui.div { id = "gen-kind", w_full = true, Kit.seg(L, {
					value = function() return kind end, options = kinds,
					commit = function(v) draft.kind = v bump() end,
				}) })
			end
			-- The model or source, with its hint; the route it implies.
			local items = {}
			for _, q in d.providers[kind] or {} do
				table.insert(items, Kit.menu_item(L, {
					label = q.label,
					shortcut = if q.hint == "fast" then "Fast" elseif q.hint == "detailed" then "Detailed" elseif q.route == "agent" then "Handoff" else nil,
					checked = p ~= nil and q.id == p.id,
					on_click = function()
						call({ action = "prefs", kind = kind, model = q.id }, function() load() end, ctx)
					end,
				}))
			end
			local menu_of = function(open: any): any
			local menu: any = {
				open = open,
				label = if kind == "svg" then "SVG provider" elseif kind == "stock" then "Stock source" else "Image model",
				anchor = ui.button {
					id = "gen-model", label = if kind == "svg" then "SVG provider" elseif kind == "stock" then "Stock source" else "Image model",
					w_full = true, h = 28, px = 8, gap = 6, rounded = 8, border = 0, bg = L.field,
					hover = { bg = L.field_active }, focus = { outline = 0 }, items = "center", on_click = ui.toggle(open),
					Kit.icon(if kind == "svg" then "path" elseif kind == "stock" then "image" else "sparkles", 13, L.faint),
					Kit.text(L, if p then p.label else "Not set up", { truncate = true, grow = 1 }),
					if p and p.hint then Kit.text(L, if p.hint == "fast" then "Fast" else "Detailed", { color = L.faint }) else ui.div {},
					Kit.icon("chevDown", 13, L.faint),
				},
			}
			for _, it in items do table.insert(menu, it) end
			for k2, v2 in Kit.pop_style(L) do menu[k2] = v2 end
			menu.w = 220
			return ui.menu(menu)
			end
			table.insert(body, ui.component(function(): any
				return menu_of(ui.use_state(false))
			end)({}))
			table.insert(body, ui.row { id = "gen-route", w_full = true, gap = 6, items = "center", h = 20,
				Kit.icon(if p and p.route == "agent" then "message" elseif p then "gear" else "alert", 12, L.faint),
				Kit.text(L, M.route_text(p, kind), { color = L.faint, truncate = true, grow = 1 }),
			})
			table.insert(body, Kit.field(L, {
				id = "gen-prompt",
				placeholder = if kind == "stock" then "Search, a few keywords" else "Describe the subject, light and palette",
				value = function() return draft.prompt end,
				commit = function(t: string) draft.prompt = t end,
			}))
			local canVary = kind == "image" and p ~= nil and p.route == "local"
			if canVary then
				table.insert(body, ui.row { id = "gen-variants", w_full = true, gap = 6, items = "center",
					Kit.text(L, "Variants", { color = L.faint }),
					ui.div { grow = 1, Kit.seg(L, {
						value = function() return draft.variants end,
						options = { { value = 1, label = "1" }, { value = 2, label = "2" }, { value = 3, label = "3" }, { value = 4, label = "4" } },
						commit = function(v) draft.variants = v bump() end,
					}) },
				})
			end
			if kind ~= "stock" then
				local on = 0
				for _, r in d.references or {} do if r.on ~= false then on += 1 end end
				if #(d.references or {}) > 0 then
					table.insert(body, ui.row { id = "gen-refs", w_full = true, gap = 6, items = "center", h = 20,
						Kit.check(L, { label = `References ({on})`, get = function() return draft.refs end,
							set = function(v) draft.refs = v bump() end }),
						ui.div { grow = 1 },
						if p and p.route == "local" and not p.references then Kit.text(L, "Ignored by this model", { color = L.faint }) else ui.div {},
					})
				end
				table.insert(body, Kit.field(L, {
					id = "gen-direction", icon = "sliders", tip = "Art direction shared by every request in this design",
					placeholder = "Art direction",
					value = function() return d.direction or "" end,
					commit = function(t: string)
						if t ~= (d.direction or "") then call({ action = "direction", did = did, text = t }, function() load() end, ctx) end
					end,
				}))
			end
			local function submit()
				if not p then
					ctx.toast("Generation", if kind == "stock" then "Configure a stock source for the local worker" else "Configure a provider for the local worker", "danger")
					return
				end
				if not string.find(draft.prompt, "%S") then
					ctx.toast("Generation", if kind == "stock" then "Type a search first" else "Write a brief first", "danger")
					return
				end
				call({ action = "submit", did = did, layer = layer, kind = kind, prompt = draft.prompt, model = p.id,
					variants = if canVary then draft.variants else 1, references = if draft.refs then nil else false },
					function(r: any)
						local job = r.jobs and r.jobs[1]
						if job and job.status == "needs_agent" then
							zeron.compose(M.handoff(did, ctx.source.name, job))
						end
						load()
					end, ctx)
			end
			table.insert(body, ui.row { w_full = true, gap = 6,
				Kit.button(L, { id = "gen-submit", kind = "primary", grow = 1, icon = if p and p.route == "agent" then "message" else "sparkles",
					label = if kind == "stock" then "Find photo" elseif p and p.route == "agent" then "Draft for agent" else "Generate",
					on_click = submit }),
			})
			-- The credit for the photo the layer shows now.
			if d.credit then
				local c = d.credit
				local who = c.photographer or c.source or ""
				table.insert(body, ui.row { id = "gen-credit", w_full = true, gap = 6, items = "center",
					Kit.icon("info", 12, L.faint),
					Kit.text(L, `{who}, {c.license}`, { color = L.faint, truncate = true, grow = 1 }),
					if c.source_url or c.photographer_url then Kit.icon_btn(L, { icon = "copy", label = "Copy credit", size = 24, icon_size = 12,
						on_click = function()
							local text = `Photo: {who}{if c.source and c.photographer then " / " .. c.source else ""}, {c.license}`
								.. (if c.source_url then " " .. c.source_url elseif c.photographer_url then " " .. c.photographer_url else "")
							pcall(ui.clipboard.write, text)
							ctx.toast("Credit copied")
						end }) else ui.div {},
				})
			end
			-- The layer's queue, newest first.
			local jobs = d.jobs or {}
			if #jobs > 0 then
				local shown = 0
				for i = #jobs, 1, -1 do
					local job = jobs[i]
					shown += 1
					if shown > 6 then break end
					local s = STATUS[job.status] or { tostring(job.status), "info" }
					local acts = {}
					local function act(icon: string, label: string, args: any, after: (() -> ())?)
						table.insert(acts, Kit.icon_btn(L, { icon = icon, label = label, size = 24, icon_size = 13,
							id = `gen-{args.action}-{job.id}`,
							on_click = function()
								args.did, args.job = did, job.id
								call(args, function() if after then after() end load() end, ctx)
							end }))
					end
					if ACTIVE[job.status] then act("x", "Cancel", { action = "cancel" }) end
					if job.status == "needs_agent" then
						table.insert(acts, Kit.icon_btn(L, { icon = "message", label = "Draft for agent again", size = 24, icon_size = 13,
							on_click = function() zeron.compose(M.handoff(did, ctx.source.name, job)) end }))
					end
					if (job.status == "conflict" and (job.result or job.hasPendingSvg)) or (job.status == "completed" and job.result and not job.applied and not job.variantAdded) then
						act("check", "Use this result", { action = "use" })
					end
					if job.status == "completed" and job.applied and not job.restored then act("undo", "Restore previous fill", { action = "restore" }) end
					if not ACTIVE[job.status] then
						act("refresh", "Retry", { action = "retry" })
						table.insert(acts, Kit.icon_btn(L, { icon = "pencil", label = "Iterate on this brief", size = 24, icon_size = 13,
							on_click = function()
								draft.prompt, draft.kind = job.prompt, job.kind
								bump()
							end }))
						act("trash", "Discard", { action = "discard" })
					end
					local row: any = { id = `gen-job-{job.id}`, w_full = true, gap = 2,
						ui.row { w_full = true, gap = 6, items = "center", h = 24,
							Kit.icon(s[2], 13, if job.status == "failed" or job.status == "conflict" then L.danger else L.faint),
							Kit.text(L, M.describe(job), { weight = 500, truncate = true, grow = 1 }),
							table.unpack(acts),
						},
						Kit.text(L, M.origin(job), { color = L.faint, truncate = true }),
						Kit.text(L, job.prompt, { color = L.faint, truncate = true }),
					}
					if job.error and job.status ~= "completed" then
						table.insert(row, Kit.text(L, job.error, { color = L.danger, truncate = true }))
					end
					if job.note then table.insert(row, Kit.text(L, job.note, { color = L.faint, truncate = true })) end
					table.insert(body, ui.column(row))
				end
			end
			local head = {}
			if d.layer and d.layer.image then
				table.insert(head, Kit.icon_btn(L, { icon = "link", label = "Use as reference", size = 24, icon_size = 13, id = "gen-add-ref",
					on_click = function()
						call({ action = "references", did = did, add = layer }, function() ctx.toast("Added as reference") load() end, ctx)
					end }))
			end
			local finished = 0
			for _, j in jobs do if not ACTIVE[j.status] then finished += 1 end end
			if finished > 1 then
				table.insert(head, Kit.icon_btn(L, { icon = "trash", label = "Clear finished", size = 24, icon_size = 13, id = "gen-clear",
					on_click = function() call({ action = "clear", did = did, layer = layer }, function() load() end, ctx) end }))
			end
			return ui.div { id = "gen-panel", w_full = true, Kit.section(L, "Generate", head, body) }
		end, { w_full = true })
	end)({})
end

function M.inspector(ctx: any, ids: { string }): any
	if #ids ~= 1 or not ctx.source or type(ctx.source.did) ~= "string" then return nil end
	return section(ctx, ctx.source.did, ids[1])
end

-- Palette rows give keyboard access to the queue and the pickers.
function M.actions(ctx: any, add: (any) -> ())
	local did = ctx.source and ctx.source.did
	if type(did) ~= "string" then return end
	local function one(): string?
		local ids = ctx.selection()
		return if #ids == 1 then ids[1] else nil
	end
	local function need_one(): string?
		return if #ctx.selection() == 1 then nil else "Select one layer"
	end
	-- The newest job on the selection matching `pick`.
	local function on_latest(pick: (any) -> boolean, action: string, none: string, done: string?)
		local layer = one()
		if not layer then return end
		call({ action = "list", did = did, layer = layer }, function(r: any)
			for i = #r.jobs, 1, -1 do
				local job = r.jobs[i]
				if pick(job) then
					call({ action = action, did = did, job = job.id }, function()
						if done then ctx.toast(done) end
					end, ctx)
					return
				end
			end
			ctx.toast(none)
		end, ctx)
	end
	add({ section = "Paint", label = "Cancel generation on selection", icon = "x", why = need_one, run = function()
		on_latest(function(j) return ACTIVE[j.status] == true end, "cancel", "Nothing is generating here", "Generation cancelled")
	end })
	add({ section = "Paint", label = "Retry generation on selection", icon = "refresh", why = need_one, run = function()
		on_latest(function(j) return not ACTIVE[j.status] end, "retry", "No finished request to retry", "Generation queued again")
	end })
	add({ section = "Paint", label = "Use kept generation result", icon = "check", why = need_one, run = function()
		on_latest(function(j) return j.status == "conflict" and (j.result ~= nil or j.hasPendingSvg == true) end, "use", "No kept result on this layer", "Result applied")
	end })
	add({ section = "Paint", label = "Restore fill before generation", icon = "undo", why = need_one, run = function()
		on_latest(function(j) return j.status == "completed" and j.applied == true and not j.restored end, "restore", "No generated fill to roll back", "Previous fill restored")
	end })
	add({ section = "Paint", label = "Use selection as generation reference", icon = "link", why = need_one, run = function()
		local layer = one()
		if layer then call({ action = "references", did = did, add = layer }, function() ctx.toast("Added as reference") end, ctx) end
	end })
	add({ section = "Paint", label = "Clear generation references", icon = "trash", run = function()
		call({ action = "list", did = did }, function(r: any)
			for _, ref in r.references or {} do
				call({ action = "references", did = did, key = ref.key, remove = true })
			end
			ctx.toast("References cleared")
		end, ctx)
	end })
	add({ section = "Paint", label = "Clear finished generations", icon = "trash", run = function()
		call({ action = "clear", did = did }, function(r: any) ctx.toast(`Cleared {r.cleared}`) end, ctx)
	end })
	-- Pickers: rows built from the providers known when the palette opened.
	local ok, info = pcall(function() return M.cached end)
	for _, kind in { "image", "svg", "stock" } do
		for _, p in (ok and info and info.providers and info.providers[kind]) or {} do
			local what = if kind == "svg" then "SVG provider" elseif kind == "stock" then "Stock source" else "Image model"
			add({ section = "Paint", label = `{what}: {p.label}`, icon = "sparkles", run = function()
				call({ action = "prefs", kind = kind, model = p.id }, function() ctx.toast(`{what} set to {p.label}`) end, ctx)
			end })
		end
	end
	call({ action = "list", did = did }, function(r: any) M.cached = r end)
end

return M
