--!nonstrict
local SavedNames = require("../../engine/saved_names")
-- Lane 13 Components in the editor: an inspector section for Instances
-- (main component, variant properties, swap, slots, overrides), Components
-- (variant set authoring with a preview of new problems before a change is
-- made), slots in Components and in Instances, combining Components into
-- variants, and Back to instance after Go to main component. Palette rows
-- reach everything from the keyboard. Every write is one `edit` (undo).

local ui = require("../pointer").ui
local Nav = require("../comp_nav")

local M = { id = "13-components" }

local CLEAR = "#00000000"

local function call(name: string, args: any, ok: (any) -> (), bad: ((any) -> ())?)
	local s = Nav.svc()
	if s == nil then
		if bad then
			bad("the Design Lab service isn't available")
		end
		return
	end
	s:call(name, args):after(ok, function(err: any)
		if bad then
			bad(err)
		end
	end)
end

-- Each mounted editor (the shell's ext_ctx, our ctx) has its own back
-- stack: two tabs can show one Design, with one source, in one VM.
local editors: { [any]: number } = setmetatable({}, { __mode = "k" }) :: any
local editor_n = 0
local function nav_state(ctx: any): any
	local n = editors[ctx]
	if not n then
		editor_n += 1
		n = editor_n
		editors[ctx] = n
	end
	return ui.state(`design.{ctx.source.did}.comp_nav.{n}`, 0)
end

local function bump(ctx: any)
	if Nav.is_open(ctx) then
		nav_state(ctx):set(Nav.depth(ctx.source, ctx))
	end
end

local wired = false
local function setup(ctx: any)
	-- (this tab's canvas for its source; every tab shares this module)
	Nav.bind(ctx.source, ctx.api, ctx)
	if wired then
		return
	end
	wired = true
	Nav.on_change(function(key: any)
		-- an editor's own stack, or a Design's (every editor showing it)
		for e in editors do
			if e == key or (type(key) == "string" and e.source and e.source.did == key) then
				bump(e)
			end
		end
	end)
	-- (lane 14's Libraries tab claims this when it is there, before or
	-- after this inspector first shows: only a fallback, never over it)
	if Nav.on_linked == nil then
		Nav.on_linked = function(main_id: string, _origin: any?)
			local prefix = string.match(main_id, "^([^:]+):") or "library"
			ctx.toast("Main component is in a library", `Open the {prefix} library to edit it`, "info")
		end
	end
end


local function edit(ctx: any, ops: { any }, label: string, done: (() -> ())?)
	ctx.source.edit(ops, label, {
		done = function(ok: boolean, err: any)
			if not ok then
				local msg = tostring(err)
				msg = string.gsub(msg, "^bad_params: ", "")
				msg = string.gsub(msg, "^op %d+ %([%a]+%): ", "")
				ctx.toast(`{label} failed`, msg, "danger")
			elseif done then
				done()
			end
		end,
	})
end

local function go_main(ctx: any, from: string, main: string)
	local select = function(ids: { string })
		ctx.source.selection:set(ids)
	end
	Nav.go(ctx.source, from, main, select, ctx)
	bump(ctx)
end

local function back(ctx: any)
	Nav.back(ctx.source, function(ids: { string })
		ctx.source.selection:set(ids)
	end, ctx)
	bump(ctx)
end

-- ── small parts ──────────────────────────────────────────────────────────

local function text(ctx: any, s: string, o: any?): Node
	return ctx.Kit.text(ctx.L, s, o)
end

local function chip(ctx: any, o: { id: string?, label: string, on: boolean?, icon: string?, on_click: (() -> ())?, tip: string? }): Node
	local L = ctx.L
	local kids: any = {
		id = o.id,
		label = o.tip or o.label,
		tooltip = o.tip,
		h = 24,
		px = 8,
		gap = 4,
		rounded = 6,
		border = 0,
		items = "center",
		shrink = 0,
		bg = if o.on then L.accent_soft else L.field,
		color = if o.on then L.accent_fg else L.fg,
		hover = { bg = if o.on then L.accent_soft else L.field_active },
		on_click = o.on_click or function() end,
	}
	if o.icon then
		table.insert(kids, ctx.Kit.icon(o.icon, 12))
	end
	table.insert(kids, ui.text { o.label, text_size = 12, color = if o.on then L.accent_fg else L.fg, font = ctx.Look.UI, truncate = true, min_w = 0, max_w = 160 })
	return ui.button(kids)
end

local function wrap(children: { Node }, id: string?): Node
	local r: any = { id = id, w_full = true, gap = 4, wrap = true, items = "center" }
	for _, c in children do
		table.insert(r, c)
	end
	return ui.row(r)
end

local function icon_btn(ctx: any, icon: string, label: string, fn: () -> (), id: string?, on: boolean?): Node
	return ctx.Kit.icon_btn(ctx.L, { icon = icon, label = label, on_click = fn, id = id, on = on })
end

local function labelled(ctx: any, label: string, body: Node): Node
	return ui.row {
		w_full = true,
		gap = 6,
		items = "center",
		min_h = 28,
		ui.div { w = 64, shrink = 0, min_w = 0, text(ctx, label, { color = ctx.L.muted, truncate = true }) },
		ui.div { grow = 1, min_w = 0, body },
	}
end

local function problems(ctx: any, lines: { string }, id: string): Node?
	if #lines == 0 then
		return nil
	end
	local col: any = { id = id, w_full = true, gap = 4 }
	for _, l in lines do
		table.insert(col, ui.row {
			w_full = true,
			gap = 6,
			items = "start",
			ui.div { shrink = 0, pt = 2, color = ctx.L.danger, ctx.Kit.icon("alert", 12) },
			ui.text { l, text_size = 12, color = ctx.L.fg, font = ctx.Look.UI, min_w = 0, grow = 1 },
		})
	end
	return ui.column(col)
end

-- A filtered list of Components to pick: { {id, name, set?, library?} }.
local function picker(ctx: any, id: string, list: { any }, pick: (c: any) -> (), first: { any }?): Node
	return ui.component(function(): Node
		local q = ui.use_state("")
		local L = ctx.L
		local rows = ui.computed(function(): { any }
			local s = string.lower(q:get())
			local out, seen = {}, {}
			for _, group in { first or {}, list } do
				for _, c in group do
					if not seen[c.id] and not c.missing and (s == "" or string.find(string.lower(c.name), s, 1, true)) then
						seen[c.id] = true
						table.insert(out, c)
						if #out >= 12 then
							return out
						end
					end
				end
			end
			return out
		end)
		return ui.column {
			id = id,
			w_full = true,
			gap = 4,
			ui.row {
				w_full = true,
				h = 28,
				px = 8,
				gap = 6,
				rounded = 8,
				bg = L.field,
				items = "center",
				ui.div { color = L.faint, shrink = 0, ctx.Kit.icon("search", 13) },
				ui.input {
					id = id .. "-search",
					label = "Search components",
					value = function(): string
						return q:get()
					end,
					on_change = function(t: string)
						q:set(t)
					end,
					placeholder = "Search components",
					placeholder_color = L.faint,
					grow = 1,
					min_w = 0,
					h = 26,
					px = 0,
					border = 0,
					bg = CLEAR,
					focus = { outline = 0 },
					text_size = 12,
					font = ctx.Look.UI,
					color = L.fg,
				},
			},
			ui.each(rows, function(c: any): Node
				local kids: any = {
					id = `{id}-{c.id}`,
					label = c.name,
					w_full = true,
					h = 28,
					px = 8,
					gap = 6,
					rounded = 6,
					border = 0,
					items = "center",
					bg = CLEAR,
					hover = { bg = L.hover },
					color = L.fg,
					on_click = function()
						pick(c)
					end,
					ui.div { shrink = 0, color = L.component, ctx.Kit.icon("component", 12) },
					ui.text { c.name, text_size = 12, color = L.fg, font = ctx.Look.UI, truncate = true, min_w = 0, grow = 1 },
				}
				if c.set or c.library then
					table.insert(kids, ui.text { c.library or c.set, text_size = 11, color = L.faint, font = ctx.Look.UI, truncate = true, min_w = 0, max_w = 80 })
				end
				return ui.button(kids)
			end, {
				key = function(c: any): string
					return c.id
				end,
			}),
		}
	end)({})
end

-- ── variant set authoring ───────────────────────────────────────────────

local function variant_change(ctx: any, set: string, change: any, label: string, pending: any)
	call("components_preview", { did = ctx.source.did, set = set, change = change }, function(p: any)
		if type(p) ~= "table" then
			return
		end
		if p.error then
			ctx.toast(`{label} failed`, p.error, "danger")
		elseif p.ok then
			local op = table.clone(change)
			op.op, op.set = "variantEdit", set
			edit(ctx, { op }, label)
		else
			pending:set({ set = set, change = change, label = label, added = p.added or {} })
		end
	end, function(err: any)
		ctx.toast(`{label} failed`, tostring(err), "danger")
	end)
end

local function pending_card(ctx: any, pending: any): Node
	local p = pending:peek()
	local L = ctx.L
	local body: any = {
		id = "comp-preview",
		w_full = true,
		gap = 6,
		p = 8,
		rounded = 8,
		bg = L.field,
		text(ctx, p.label, { weight = 600 }),
	}
	local list = problems(ctx, p.added, "comp-preview-problems")
	if list then
		table.insert(body, list)
	end
	table.insert(body, ui.row {
		w_full = true,
		gap = 6,
		ctx.Kit.button(L, { id = "comp-preview-apply", label = "Apply anyway", kind = "primary", grow = 1, on_click = function()
			local op = table.clone(p.change)
			op.op, op.set = "variantEdit", p.set
			pending:set(nil)
			edit(ctx, { op }, p.label)
		end }),
		ctx.Kit.button(L, { id = "comp-preview-cancel", label = "Cancel", grow = 1, on_click = function()
			pending:set(nil)
		end }),
	})
	return ui.column(body)
end

local function set_editor(ctx: any, sel: any, ui_st: any, pending: any): Node
	local L, Kit = ctx.L, ctx.Kit
	local s = sel.setinfo
	local id = sel.id
	local mine = sel.props or {}
	local body: { Node } = {}
	table.insert(body, Kit.field(L, {
		id = "comp-set-name",
		tip = "Variant set name",
		icon = "component",
		value = function(): string?
			return s.name
		end,
		commit = function(t: string)
			if t ~= "" and t ~= s.name then
				variant_change(ctx, s.name, { action = "renameSet", to = t }, "Rename variant set", pending)
			end
		end,
	}))
	for i, ax in s.axes do
		local renaming = ui_st.rename == ax.name
		local name_field = Kit.field(L, {
			id = `comp-prop-{i}`,
			tip = "Property name",
			value = function(): string?
				return ax.name
			end,
			commit = function(t: string)
				if t ~= "" and t ~= ax.name then
					variant_change(ctx, s.name, { action = "renameProperty", from = ax.name, to = t }, "Rename property", pending)
				end
			end,
		})
		local value_field = Kit.field(L, {
			id = `comp-value-{i}`,
			tip = "Value of this variant (empty matches any value)",
			placeholder = "Any",
			value = function(): string?
				return mine[ax.name] or ""
			end,
			commit = function(t: string)
				local v = if t == "" then "__null" else t
				if (mine[ax.name] or "") ~= t then
					variant_change(ctx, s.name, { action = "setValue", id = id, axis = ax.name, value = v }, "Set variant value", pending)
				end
			end,
		})
		table.insert(body, ui.row {
			id = `comp-axis-{i}`,
			w_full = true,
			gap = 6,
			items = "center",
			ui.div { grow = 1, basis = 0, min_w = 0, name_field },
			ui.div { grow = 1, basis = 0, min_w = 0, value_field },
			icon_btn(ctx, SavedNames.SCRIPT_GLOBAL, `Rename values of {ax.name}`, function()
				ui_st.rename = if renaming then nil else ax.name
				ui_st.bump()
			end, `comp-rename-values-{i}`, renaming),
			icon_btn(ctx, "minus", `Remove property {ax.name}`, function()
				variant_change(ctx, s.name, { action = "removeProperty", name = ax.name }, `Remove property {ax.name}`, pending)
			end, `comp-remove-prop-{i}`),
		})
		local chips: { Node } = {}
		for j, v in ax.values do
			table.insert(chips, chip(ctx, {
				id = `comp-axis-{i}-value-{j}`,
				label = v,
				on = mine[ax.name] == v,
				tip = if j == 1 then `{v} (default)` else v,
				on_click = function()
					if mine[ax.name] ~= v then
						variant_change(ctx, s.name, { action = "setValue", id = id, axis = ax.name, value = v }, "Set variant value", pending)
					end
				end,
			}))
		end
		table.insert(chips, chip(ctx, {
			id = `comp-axis-{i}-any`,
			label = "Any",
			on = mine[ax.name] == nil,
			tip = "Matches any value",
			on_click = function()
				if mine[ax.name] ~= nil then
					variant_change(ctx, s.name, { action = "setValue", id = id, axis = ax.name, value = "__null" }, "Set variant value", pending)
				end
			end,
		}))
		table.insert(body, wrap(chips, `comp-axis-{i}-values`))
		if renaming then
			for j, v in ax.values do
				table.insert(body, ui.row {
					w_full = true,
					gap = 6,
					items = "center",
					ui.div { grow = 1, min_w = 0, Kit.field(L, {
						id = `comp-axis-{i}-rename-{j}`,
						tip = `Rename {v} in every variant`,
						value = function(): string?
							return v
						end,
						commit = function(t: string)
							if t ~= "" and t ~= v then
								variant_change(ctx, s.name, { action = "renameValue", axis = ax.name, from = v, to = t }, "Rename value", pending)
							end
						end,
					}) },
					icon_btn(ctx, "check", `Make {v} the default`, function()
						variant_change(ctx, s.name, { action = "makeDefault", axis = ax.name, value = v }, "Set default value", pending)
					end, `comp-axis-{i}-default-{j}`, j == 1),
				})
			end
		end
	end
	if ui_st.adding then
		local name, value = { t = "" }, { t = "" }
		table.insert(body, ui.row {
			id = "comp-add-prop-form",
			w_full = true,
			gap = 6,
			items = "center",
			ui.div { grow = 1, basis = 0, min_w = 0, Kit.field(L, {
				id = "comp-add-prop-name",
				tip = "New property",
				placeholder = "Property",
				value = function(): string?
					return name.t
				end,
				commit = function(t: string)
					name.t = t
				end,
			}) },
			ui.div { grow = 1, basis = 0, min_w = 0, Kit.field(L, {
				id = "comp-add-prop-value",
				tip = "Its value on every variant",
				placeholder = "Default",
				value = function(): string?
					return value.t
				end,
				commit = function(t: string)
					value.t = t
				end,
			}) },
			icon_btn(ctx, "check", "Add property", function()
				if name.t == "" then
					ctx.toast("Add property failed", "Give the property a name", "danger")
					return
				end
				ui_st.adding = false
				ui_st.bump()
				variant_change(ctx, s.name, { action = "addProperty", name = name.t, value = if value.t == "" then "Default" else value.t }, "Add property", pending)
			end, "comp-add-prop-ok"),
		})
	end
	table.insert(body, ui.row {
		w_full = true,
		gap = 6,
		Kit.button(L, { id = "comp-add-prop", label = "Property", icon = "plus", grow = 1, on_click = function()
			ui_st.adding = not ui_st.adding
			ui_st.bump()
		end }),
		Kit.button(L, { id = "comp-add-variant", label = "Variant", icon = "plus", grow = 1, on_click = function()
			edit(ctx, { { op = "variantEdit", set = s.name, action = "addVariant", from = id } }, "Add variant")
		end }),
	})
	local probs = problems(ctx, s.problems, "comp-set-problems")
	if probs then
		table.insert(body, probs)
	end
	if pending:get() then
		table.insert(body, pending_card(ctx, pending))
	end
	return Kit.section(L, "Variants", nil, body)
end

-- ── sections by selection kind ───────────────────────────────────────────

local function slot_rows(ctx: any, inst_id: string, slots: { any }, ui_st: any, choices: { any }): { Node }
	local rows: { Node } = {}
	for i, sl in slots do
		local open = ui_st.slot == sl.id
		table.insert(rows, ui.row {
			id = `comp-slot-{i}`,
			w_full = true,
			gap = 6,
			items = "center",
			min_h = 28,
			ui.div { shrink = 0, color = ctx.L.faint, ctx.Kit.icon("frame", 12) },
			ui.div { grow = 1, min_w = 0, text(ctx, sl.name, { truncate = true }) },
			text(ctx, tostring(sl.count), { color = ctx.L.muted }),
			icon_btn(ctx, "plus", `Add to {sl.name}`, function()
				ui_st.slot = if open then nil else sl.id
				ui_st.bump()
			end, `comp-slot-{i}-add`, open),
			icon_btn(ctx, "refresh", `Reset {sl.name} to the main component's content`, function()
				edit(ctx, { { op = "slot", id = sl.id, action = "reset" } }, "Reset slot")
			end, `comp-slot-{i}-reset`),
		})
		if open then
			table.insert(rows, picker(ctx, `comp-slot-{i}-pick`, choices, function(c: any)
				ui_st.slot = nil
				ui_st.bump()
				edit(ctx, { { op = "slot", id = sl.id, action = "insert", nodes = { { type = "instance", ref = c.id, name = c.name } } } }, "Add to slot")
			end, sl.recommended))
		end
	end
	local _ = inst_id
	return rows
end

local function instance_section(ctx: any, sel: any, ui_st: any): Node
	local L, Kit = ctx.L, ctx.Kit
	local main = sel.main or {}
	local actions: { Node } = {}
	if not main.missing then
		table.insert(actions, icon_btn(ctx, "target", "Go to main component", function()
			go_main(ctx, sel.id, main.id)
		end, "comp-go-main"))
	end
	table.insert(actions, icon_btn(ctx, "swap", "Swap component", function()
		ui_st.swap = not ui_st.swap
		ui_st.bump()
	end, "comp-swap", ui_st.swap))
	if sel.kind == "instance" and (sel.overrides or 0) > 0 then
		table.insert(actions, icon_btn(ctx, "undo", "Reset overrides", function()
			edit(ctx, { { op = "update", id = sel.id, props = { descendants = "__null" } } }, "Reset overrides")
		end, "comp-reset-overrides"))
	end
	local body: { Node } = {}
	local head: any = {
		id = "comp-main",
		w_full = true,
		gap = 6,
		items = "center",
		min_h = 24,
		ui.div { shrink = 0, color = L.component, Kit.icon("component", 12) },
		ui.div { grow = 1, min_w = 0, text(ctx, if main.missing then `Missing: {main.name or main.id or "component"}` else tostring(main.name or "Missing component"), { truncate = true, color = if main.missing then L.danger else L.fg }) },
	}
	if main.library then
		table.insert(head, chip(ctx, { id = "comp-main-library", label = main.library, icon = "link", tip = `From the {main.library} library` }))
	end
	if main.removed then
		table.insert(head, chip(ctx, { id = "comp-main-removed", label = "Removed", icon = "alert", tip = `Removed from the library in revision {main.removed}: kept while Instances use it` }))
	end
	table.insert(body, ui.row(head))
	if sel.axes then
		local mine = sel.props or {}
		for i, ax in sel.axes do
			local bound = sel.bound and sel.bound[ax.name]
			local chips: { Node } = {}
			if bound then
				table.insert(chips, chip(ctx, { id = `comp-inst-axis-{i}-bound`, label = bound, icon = "link", tip = `Bound to {bound}` }))
			else
				for j, v in ax.values do
					table.insert(chips, chip(ctx, {
						id = `comp-inst-axis-{i}-value-{j}`,
						label = v,
						on = mine[ax.name] == v,
						on_click = function()
							if mine[ax.name] ~= v then
								edit(ctx, { { op = "update", id = sel.id, props = { props = { [ax.name] = v } } } }, "Change variant")
							end
						end,
					}))
				end
			end
			table.insert(body, labelled(ctx, ax.name, wrap(chips, `comp-inst-axis-{i}`)))
		end
	end
	if ui_st.swap then
		table.insert(body, picker(ctx, "comp-swap-pick", sel.choices or {}, function(c: any)
			ui_st.swap = false
			ui_st.bump()
			edit(ctx, { { op = "swap", id = sel.id, ref = c.id } }, "Swap component")
		end))
	end
	for _, r in slot_rows(ctx, sel.id, sel.slots or {}, ui_st, sel.choices or {}) do
		table.insert(body, r)
	end
	return Kit.section(L, if sel.kind == "nested" then "Nested instance" else "Instance", actions, body)
end

local function component_section(ctx: any, sel: any): Node
	local L, Kit = ctx.L, ctx.Kit
	local body: { Node } = {
		ui.row {
			w_full = true,
			gap = 6,
			items = "center",
			ui.div { shrink = 0, color = L.instance, Kit.icon("instance", 12) },
			text(ctx, if (sel.instances or 0) == 1 then "1 instance" else `{sel.instances or 0} instances`, { color = L.muted, grow = 1 }),
		},
	}
	if not sel.set then
		table.insert(body, Kit.button(L, { id = "comp-make-variants", label = "Add variant", icon = "plus", w = "100%", on_click = function()
			edit(ctx, { { op = "combineVariants", ids = { sel.id }, addVariant = true } }, "Add variant")
		end }))
	end
	return Kit.section(L, "Component", nil, body)
end

local function comp_frame_section(ctx: any, sel: any, ui_st: any): Node
	local L, Kit = ctx.L, ctx.Kit
	local is_slot = sel.slot ~= nil and sel.slot ~= false
	local body: { Node } = {
		Kit.check(L, { id = "comp-slot-toggle", label = "Slot", get = function(): boolean?
			return is_slot
		end, set = function(on: boolean)
			edit(ctx, { { op = "update", id = sel.id, props = { slot = if on then {} else "__null" } } }, if on then "Make slot" else "Remove slot")
		end }),
	}
	if is_slot then
		local chips: { Node } = {}
		local ids = {}
		for i, r in sel.recommended or {} do
			table.insert(ids, r.id)
			table.insert(chips, chip(ctx, { id = `comp-slot-rec-{i}`, label = r.name, icon = "x", tip = `Remove {r.name} from the recommended components`, on_click = function()
				local keep = {}
				for _, x in ids do
					if x ~= r.id then
						table.insert(keep, x)
					end
				end
				for _, x in sel.recommended do
					if x.id ~= r.id and not table.find(keep, x.id) then
						table.insert(keep, x.id)
					end
				end
				edit(ctx, { { op = "update", id = sel.id, props = { slot = keep } } }, "Change slot")
			end }))
		end
		table.insert(chips, chip(ctx, { id = "comp-slot-rec-add", label = "Recommend", icon = "plus", on = ui_st.rec, on_click = function()
			ui_st.rec = not ui_st.rec
			ui_st.bump()
		end }))
		table.insert(body, wrap(chips, "comp-slot-recommended"))
		if ui_st.rec then
			table.insert(body, picker(ctx, "comp-slot-rec-pick", sel.choices or {}, function(c: any)
				local list = {}
				for _, r in sel.recommended or {} do
					table.insert(list, r.id)
				end
				if not table.find(list, c.id) then
					table.insert(list, c.id)
				end
				ui_st.rec = false
				ui_st.bump()
				edit(ctx, { { op = "update", id = sel.id, props = { slot = list } } }, "Change slot")
			end))
		end
	end
	return Kit.section(L, "Slot", nil, body)
end

local function slot_section(ctx: any, sel: any, choices: { any }, ui_st: any): Node
	local L, Kit = ctx.L, ctx.Kit
	local body: { Node } = {
		ui.row {
			w_full = true,
			gap = 6,
			items = "center",
			text(ctx, `{sel.count or 0} layers`, { color = L.muted, grow = 1 }),
			if sel.filled then chip(ctx, { id = "comp-slot-overridden", label = "Overridden", on = true }) else ui.div {},
		},
		picker(ctx, "comp-slot-pick", choices, function(c: any)
			edit(ctx, { { op = "slot", id = sel.id, action = "insert", nodes = { { type = "instance", ref = c.id, name = c.name } } } }, "Add to slot")
		end, sel.recommended),
	}
	local actions = {}
	if sel.filled then
		table.insert(actions, icon_btn(ctx, "refresh", "Reset to the main component's content", function()
			edit(ctx, { { op = "slot", id = sel.id, action = "reset" } }, "Reset slot")
		end, "comp-slot-reset"))
	end
	local _ = ui_st
	return Kit.section(L, "Slot", actions, body)
end

local function slot_child_section(ctx: any, sel: any): Node
	local L, Kit = ctx.L, ctx.Kit
	local i, n = sel.index or 0, sel.siblings or 1
	return Kit.section(L, "In slot", {
		icon_btn(ctx, "arrowLeft", "Move earlier", function()
			if i > 0 then
				edit(ctx, { { op = "slot", id = sel.slot, action = "move", ids = { sel.id }, index = i - 1 } }, "Move in slot")
			end
		end, "comp-slotchild-up"),
		icon_btn(ctx, "arrowRight", "Move later", function()
			if i < n - 1 then
				edit(ctx, { { op = "slot", id = sel.slot, action = "move", ids = { sel.id }, index = i + 1 } }, "Move in slot")
			end
		end, "comp-slotchild-down"),
		icon_btn(ctx, "trash", "Remove from slot", function()
			edit(ctx, { { op = "slot", id = sel.slot, action = "remove", ids = { sel.id } } }, "Remove from slot")
		end, "comp-slotchild-remove"),
	}, {})
end

local function multi_section(ctx: any, info: any, ids: { string }): Node?
	local all = true
	for _, k in info.kinds or {} do
		if not k.top or k.set or not (k.component or k.type ~= nil) then
			all = false
		end
	end
	if not all or #ids < 2 then
		return nil
	end
	return ctx.Kit.section(ctx.L, "Components", nil, {
		ctx.Kit.button(ctx.L, { id = "comp-combine", label = "Combine as variants", icon = "component", w = "100%", on_click = function()
			edit(ctx, { { op = "combineVariants", ids = ids } }, "Combine as variants")
		end }),
	})
end

local function all_components(info: any): { any }
	-- (every Component of the Design, from its sets and the swap choices)
	local out, seen = {}, {}
	for _, c in (info.sel and info.sel.choices) or {} do
		if not seen[c.id] then
			seen[c.id] = true
			table.insert(out, c)
		end
	end
	return out
end

function M.inspector(ctx: any, ids: { string }): Node?
	setup(ctx)
	local did = ctx.source.did
	if type(did) ~= "string" then
		return nil
	end
	local nav_n = nav_state(ctx):get()
	if #ids == 0 and nav_n == 0 then
		return nil
	end
	-- (The hub keeps this component, and its state, across selections: read
	-- the selection live and drop an answer meant for another one.)
	local function live_ids(): { string }
		local cur = ctx.source.selection:get()
		return if type(cur) == "table" then cur else {}
	end
	return ui.component(function(): Node
		local info = ui.use_state(nil :: any)
		local pending = ui.use_state(nil :: any)
		local rev = ui.use_state(0)
		local ui_st: any = { swap = false, adding = false }
		ui_st.bump = function()
			rev:set(rev:peek() + 1)
		end
		local changed = ui.state(`design.{did}.last_changed`, nil :: any)
		ui.effect(function()
			local _ = changed:get()
			local cur = live_ids()
			local want = table.concat(cur, ",")
			if #cur == 0 then
				info:set({ count = 0, key = want })
				return
			end
			call("components_info", { did = did, ids = table.clone(cur) }, function(r: any)
				if table.concat(ctx.source.selection:peek() or {}, ",") ~= want then
					return -- the selection moved on meanwhile
				end
				local out = if type(r) == "table" then table.clone(r) else { error = "no answer" }
				out.key = want
				info:set(out)
			end, function(err: any)
				info:set({ error = tostring(err), key = want })
			end)
		end)
		return ui.presence(function(): string
			local k = table.concat(live_ids(), ",")
			local r = info:get()
			local p = pending:get()
			local fresh = r ~= nil and r.key == k
			return `{k}|{if fresh then tostring(r.version) .. (r.sel and r.sel.kind or "") else "-"}|{rev:get()}|{if p then p.label else ""}|{nav_state(ctx):get()}`
		end, function(_: string): Node
			local cur = ctx.source.selection:peek() or {}
			local r = info:peek()
			if r and r.key ~= table.concat(cur, ",") then
				r = nil -- an answer for the previous selection
			end
			local nav_now = nav_state(ctx):peek()
			local col: any = { id = "comp-inspector", w_full = true }
			if nav_now > 0 then
				table.insert(col, ui.div {
					id = "comp-back-bar",
					w_full = true,
					pt = 8,
					pr = 14,
					pb = 8,
					pl = 15,
					ctx.Kit.button(ctx.L, { id = "comp-back", label = "Back to instance", icon = "arrowLeft", w = "100%", on_click = function()
						back(ctx)
					end }),
				})
			end
			if r and r.sel then
				local sel = r.sel
				if sel.kind == "instance" or sel.kind == "nested" then
					table.insert(col, instance_section(ctx, sel, ui_st))
				elseif sel.kind == "component" then
					table.insert(col, component_section(ctx, sel))
					if sel.setinfo then
						table.insert(col, set_editor(ctx, sel, ui_st, pending))
					end
				elseif sel.kind == "comp_frame" then
					table.insert(col, comp_frame_section(ctx, sel, ui_st))
				elseif sel.kind == "slot" then
					table.insert(col, slot_section(ctx, sel, all_components(r), ui_st))
				elseif sel.kind == "slotchild" then
					table.insert(col, slot_child_section(ctx, sel))
				end
			elseif r and (r.count or 0) > 1 then
				local m = multi_section(ctx, r, cur)
				if m then
					table.insert(col, m)
				end
			end
			if #col == 0 then
				return ui.div { id = "comp-inspector", w_full = true, h = 0 }
			end
			return ui.column(col)
		end, { w_full = true })
	end)({})
end

-- ── palette and context menu ─────────────────────────────────────────────

local function one(ctx: any, fn: (sel: any, info: any) -> ())
	local ids = ctx.selection()
	if #ids ~= 1 then
		ctx.toast("Select one layer")
		return
	end
	call("components_info", { did = ctx.source.did, ids = ids }, function(r: any)
		if type(r) == "table" and r.sel then
			fn(r.sel, r)
		end
	end, function(err: any)
		ctx.toast("Components unavailable", tostring(err), "danger")
	end)
end

local function go_selected(ctx: any)
	one(ctx, function(sel: any)
		if (sel.kind == "instance" or sel.kind == "nested") and sel.main then
			go_main(ctx, sel.id, sel.main.id)
		else
			ctx.toast("Select an instance", "Go to main component works on instances")
		end
	end)
end

function M.actions(ctx: any, add: (any) -> ())
	setup(ctx)
	local did = ctx.source.did
	add({ section = "Components", label = "Go to main component", icon = "target", why = function(): string?
		return if #ctx.selection() ~= 1 then "Select an instance" else nil
	end, run = function()
		go_selected(ctx)
	end })
	add({ section = "Components", label = "Back to instance", icon = "arrowLeft", why = function(): string?
		return if type(did) ~= "string" or Nav.depth(ctx.source, ctx) == 0 then "No instance to return to" else nil
	end, run = function()
		back(ctx)
	end })
	add({ section = "Components", label = "Combine as variants", icon = "component", why = function(): string?
		return if #ctx.selection() < 2 then "Select two or more components" else nil
	end, run = function()
		edit(ctx, { { op = "combineVariants", ids = ctx.selection() } }, "Combine as variants")
	end })
	add({ section = "Components", label = "Add variant", icon = "plus", why = function(): string?
		return if #ctx.selection() ~= 1 then "Select a component" else nil
	end, run = function()
		one(ctx, function(sel: any)
			if sel.kind ~= "component" then
				ctx.toast("Select a component")
			elseif sel.set then
				edit(ctx, { { op = "variantEdit", set = sel.set, action = "addVariant", from = sel.id } }, "Add variant")
			else
				edit(ctx, { { op = "combineVariants", ids = { sel.id }, addVariant = true } }, "Add variant")
			end
		end)
	end })
	add({ section = "Components", label = "Reset overrides", icon = "undo", why = function(): string?
		return if #ctx.selection() ~= 1 then "Select an instance" else nil
	end, run = function()
		one(ctx, function(sel: any)
			if sel.kind == "instance" then
				edit(ctx, { { op = "update", id = sel.id, props = { descendants = "__null" } } }, "Reset overrides")
			else
				ctx.toast("Select an instance")
			end
		end)
	end })
	add({ section = "Components", label = "Make slot", icon = "frame", why = function(): string?
		return if #ctx.selection() ~= 1 then "Select a frame inside a component" else nil
	end, run = function()
		one(ctx, function(sel: any)
			if sel.kind == "comp_frame" then
				edit(ctx, { { op = "update", id = sel.id, props = { slot = if sel.slot ~= nil and sel.slot ~= false then "__null" else {} } } }, if sel.slot ~= nil and sel.slot ~= false then "Remove slot" else "Make slot")
			else
				ctx.toast("Select a frame inside a component")
			end
		end)
	end })
	add({ section = "Components", label = "Check variant sets", icon = "alert", run = function()
		call("components_info", { did = did, ids = {} }, function(r: any)
			local bad, lines = 0, {}
			for _, s in (r and r.sets) or {} do
				if #s.problems > 0 then
					bad += 1
					for _, l in s.problems do
						if #lines < 6 then
							table.insert(lines, `{s.name}: {l}`)
						end
					end
				end
			end
			local n = #((r and r.sets) or {})
			if bad == 0 then
				ctx.toast(if n == 0 then "No variant sets" else `{n} variant sets, no problems`)
			else
				ctx.toast(`{bad} of {n} variant sets have problems`, table.concat(lines, "\n"), "danger")
			end
		end)
	end })
end

function M.context_menu(ctx: any, ids: { string }, add: any, sep: any)
	setup(ctx)
	local did = ctx.source.did
	sep()
	if #ids == 1 then
		add("Go to main component", nil, function()
			go_selected(ctx)
		end)
	end
	if type(did) == "string" and Nav.depth(ctx.source, ctx) > 0 then
		add("Back to instance", nil, function()
			back(ctx)
		end)
	end
	if #ids > 1 then
		add("Combine as variants", nil, function()
			edit(ctx, { { op = "combineVariants", ids = ids } }, "Combine as variants")
		end)
	end
end

return M
