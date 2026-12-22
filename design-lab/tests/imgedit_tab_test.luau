--!nonstrict
-- tab/ext/p18_image_edit.luau and tab/imgedit_sheet.luau with a stand-in ui:
-- luau design-lab/tests/imgedit_tab_test.luau -a "$(cat design-lab/overlay/tab/ext/p18_image_edit.luau)" "$(cat design-lab/overlay/tab/imgedit_sheet.luau)"
local ext_src, sheet_src = ...

local states = {}
local function state(v)
	local s = { v = v }
	function s:get() return self.v end
	function s:peek() return self.v end
	function s:set(x) self.v = x end
	return s
end
local calls, composed, timers = {}, {}, {}
local pathlog = {}
local function node(kind)
	return function(p)
		p = p or {}
		p.kind = kind
		return p
	end
end
local ui = {
	component = function(fn) return function(props) return fn(props) end end,
	use_state = state,
	state = function(name, v)
		states[name] = states[name] or state(v)
		return states[name]
	end,
	effect = function(fn) fn() end,
	after = function(_ms, fn) table.insert(timers, fn) end,
	div = node("div"), row = node("row"), column = node("column"), text = node("text"),
	canvas = node("canvas"), overlay = node("overlay"), popover = node("popover"), button = node("button"),
	presence = function(get, build, o) return { kind = "presence", get = get, build = build, o = o } end,
	open_files = function() return { after = function() end } end,
	path = function()
		local p = { ops = {} }
		local function add(name)
			return function(self, ...)
				table.insert(self.ops, { name, ... })
				table.insert(pathlog, name)
				return self
			end
		end
		p.move, p.line, p.cubic, p.close = add("move"), add("line"), add("cubic"), add("close")
		return p
	end,
}
local Kit = setmetatable({}, { __index = function(_, k)
	return function(_L, o, ...)
		return { kind = "kit." .. k, o = o }
	end
end })
Kit.section = function(_L, title, _a, body) return { kind = "section", title = title, body = body } end
local service = {
	call = function(_self, name, args)
		table.insert(calls, { name = name, args = args })
		return { after = function(_p, ok)
			if name == "imgedit_info" then
				ok({ did = args.did, version = 1, localImage = false, jobs = {},
					layers = { { id = args.ids[1], key = "k1", w = 100, h = 80, editable = true } } })
			elseif name == "imgedit_apply" then
				local jobs = {}
				for _, id in args.ids do
					table.insert(jobs, { ticket = "t-" .. id, did = args.did, layer = id, op = args.op, status = "queued" })
				end
				ok({ jobs = jobs })
			elseif name == "imgedit_preview" then
				ok({ op = args.op, key = "pv1", w = 100, h = 80 })
			elseif name == "imgedit_status" then
				local jobs = {}
				for _, t in args.tickets do
					table.insert(jobs, { ticket = t, did = "d1", op = "cutout", status = "failed", error = "boom" })
				end
				ok({ jobs = jobs })
			else
				ok({})
			end
		end }
	end,
}
local zeron = { service = function() return service end, compose = function(t) table.insert(composed, t) end, toast = function() end }
local Draw = { images = {}, ensure = function(keys, done) done() end }

local function loader(src, extra)
	local mod = assert(loadstring(src))
	setfenv(mod, setmetatable({ require = function(name)
		if extra and extra[name] then return extra[name] end
		if name == "./pointer" or name == "../pointer" then return { ui = ui } end
		if name == "./kit" or name == "../kit" then return Kit end
		if name == "./look" or name == "../look" then return { UI = "Inter" } end
		if name == "./draw" then return Draw end
		if name == "../zeron" or name == "../../zeron" then return function() return zeron end end
		if name == "./assets" then return {} end
		error("unexpected require " .. name)
	end }, { __index = getfenv() }))
	return mod()
end

local Sheet = loader(sheet_src)
local Ext = loader(ext_src, { ["../imgedit_sheet"] = Sheet })

local toasts = {}
local selection = {}
local roots = state({
	{ nodes = {
		{ id = "photo", fill = { { src = "img:k1" } } },
		{ id = "logo", fill = { { color = "#fff" }, { src = "img:k2" } } },
		{ id = "box", fill = { { color = "#000" } } },
	} },
})
local ctx = {
	L = setmetatable({}, { __index = function() return "#888" end }), Kit = Kit,
	source = { did = "d1", roots = roots, selection = state(selection) },
	selection = function() return selection end,
	toast = function(t, b, tone) table.insert(toasts, { t = t, b = b, tone = tone }) end,
}

local n_ok, n_fail = 0, 0
local function test(name, fn)
	local ok, err = pcall(fn)
	if ok then n_ok += 1 else n_fail += 1 print("FAIL " .. name .. ": " .. tostring(err)) end
end

test("image layers come from the drawn scene", function()
	local found, n = Ext.image_layers(ctx, { "photo", "logo", "box", "gone" })
	assert(n == 2 and found.photo == "k1" and found.logo == "k2" and found.box == nil)
end)

test("inspector only for image selections", function()
	assert(Ext.inspector(ctx, {}) == nil)
	assert(Ext.inspector(ctx, { "box" }) == nil)
	local sec = Ext.inspector(ctx, { "photo" })
	assert(sec and sec.kind == "section" and sec.title == "Image")
	local pop = sec.body[1]
	assert(pop.kind == "popover" and pop.anchor.id == "imgedit-panel")
	assert(calls[#calls].name == "imgedit_info")
end)

test("palette rows explain why they are off and open the editor", function()
	local acts = {}
	Ext.actions(ctx, function(a) table.insert(acts, a) end)
	local labels = {}
	for _, a in acts do
		labels[a.label] = a
		assert(a.section == "Paint")
	end
	for _, l in { "Remove background", "Replace background", "Vectorize image", "Remove background now", "Restore original image" } do
		assert(labels[l], "missing " .. l)
	end
	selection = {}
	assert(labels["Remove background"].why() == "Select an image layer")
	selection = { "photo" }
	ctx.selection = function() return selection end
	assert(labels["Remove background"].why() == nil)
	labels["Vectorize image"].run()
	assert(Sheet.open_state():peek() == "vectorize")
	Sheet.open_state():set("")
	labels["Remove background now"].run()
	local last = calls[#calls]
	assert(last.name == "imgedit_apply" and last.args.op == "cutout" and last.args.ids[1] == "photo")
	-- the job is tracked; a failure turns into a toast
	for _ = 1, 3 do
		local t = table.remove(timers, 1)
		if t then t() end
	end
	local saw = false
	for _, t in toasts do
		if t.tone == "danger" and t.b == "boom" then saw = true end
	end
	assert(saw, "failure toast")
end)

test("context menu rows", function()
	local rows = {}
	local seps = 0
	Ext.context_menu(ctx, { "photo" }, function(label) table.insert(rows, label) end, function() seps += 1 end)
	assert(#rows == 4 and rows[1] == "Remove background" and rows[4] == "Restore original image" and seps == 1)
	rows = {}
	Ext.context_menu(ctx, { "box" }, function(label) table.insert(rows, label) end, function() end)
	assert(#rows == 1 and rows[1] == "Restore original image")
	rows = {}
	Ext.context_menu(ctx, {}, function(label) table.insert(rows, label) end, function() end)
	assert(#rows == 0)
end)

test("sheet builds for each op and applies a batch", function()
	for op in Sheet.OPS do
		local closed = false
		local got = nil
		local view = Sheet.Sheet({ ctx = ctx, did = "d1", op = op, ids = { "photo", "logo" },
			info = { localImage = false, layers = { { id = "photo", key = "k1", w = 100, h = 80, editable = true } } },
			on_jobs = function(j) got = j end, close = function() closed = true end })
		assert(view.id == "imgedit-sheet")
		-- the preview call fires after the debounce
		for _ = 1, 4 do
			local t = table.remove(timers, 1)
			if t then t() end
		end
		local apply
		local function find(n)
			if type(n) ~= "table" then return end
			if n.kind == "kit.button" and n.o and n.o.id == "imgedit-apply" then apply = n.o end
			for _, c in n do find(c) end
		end
		find(view)
		assert(apply and apply.label == "Apply to 2 layers", op)
		apply.on_click()
		assert(got and #got == 2 and closed, op)
		local applied = nil
		for _, c in calls do
			if c.name == "imgedit_apply" and c.args.op == op then applied = c.args end
		end
		assert(applied and applied.ids[2] == "logo")
		if op == "replace" then
			assert(applied.params.provider == "color" and applied.params.color == "#f4f4f5")
		end
		if op ~= "vectorize" then
			assert(type(applied.params.strokes) == "table")
		end
	end
end)

test("vector path data draws with moves, lines and curves", function()
	pathlog = {}
	Sheet.to_path("M 0 0 L 10 0 C 10 5 5 10 0 10 Z M 2 2 L 3 3 Z", 2, 1, 1)
	assert(table.concat(pathlog, ",") == "move,line,cubic,close,move,line,close")
end)

-- every node of a view, presence bodies built as they are now
local function each(n, fn, seen)
	seen = seen or {}
	if type(n) ~= "table" or seen[n] then return end
	seen[n] = true
	fn(n)
	if n.kind == "presence" then each(n.build(n.get()), fn, seen) end
	for _, c in n do each(c, fn, seen) end
end
local function find(view, pred)
	local got
	each(view, function(n) if not got and pred(n) then got = n end end)
	return got
end

test("chosen local model goes with the job", function()
	local view = Sheet.Sheet({ ctx = ctx, did = "d1", op = "replace", ids = { "photo" },
		info = { localImage = true, providers = { { id = "fast", label = "Fast", hint = "fast" }, { id = "detailed", label = "Detailed" } },
			layers = { { id = "photo", key = "k1", w = 100, h = 80, editable = true } } },
		on_jobs = function() end, close = function() end })
	assert(not find(view, function(n) return n.id == "imgedit-model" end), "no picker before Model")
	local seg = find(view, function(n)
		if n.kind ~= "kit.seg" or not n.o.options then return false end
		for _, o in n.o.options do if o.value == "local" then return true end end
		return false
	end)
	seg.o.commit("local")
	local col = find(view, function(n) return n.id == "imgedit-model" end)
	assert(col, "picker shown with two models")
	local mseg = find(col, function(n) return n.kind == "kit.seg" end)
	assert(#mseg.o.options == 3 and mseg.o.options[1].label == "Auto" and mseg.o.options[3].value == "detailed")
	mseg.o.commit("detailed")
	find(col, function(n) return n.kind == "kit.field" and n.o.id == "imgedit-prompt" end).o.commit("a quiet beach")
	find(view, function(n) return n.kind == "kit.button" and n.o.id == "imgedit-apply" end).o.on_click()
	local applied
	for _, c in calls do
		if c.name == "imgedit_apply" and c.args.op == "replace" then applied = c.args end
	end
	assert(applied.params.provider == "local" and applied.params.model == "detailed" and applied.params.prompt == "a quiet beach",
		applied.params.model)
	-- one model: no picker
	local one = Sheet.Sheet({ ctx = ctx, did = "d1", op = "replace", ids = { "photo" },
		info = { localImage = true, providers = { { id = "fast", label = "Fast" } },
			layers = { { id = "photo", key = "k1", w = 100, h = 80, editable = true } } },
		on_jobs = function() end, close = function() end })
	find(one, function(n)
		return n.kind == "kit.seg" and n.o.options and n.o.options[3] and n.o.options[3].value == "local"
	end).o.commit("local")
	assert(not find(one, function(n) return n.id == "imgedit-model" end))
end)

test("a reduced save is labelled before Apply", function()
	local view = Sheet.Sheet({ ctx = ctx, did = "d1", op = "cutout", ids = { "photo" },
		info = { localImage = false, layers = { { id = "photo", key = "k1", w = 3000, h = 1500, apply_w = 1500, apply_h = 750, editable = true } } },
		on_jobs = function() end, close = function() end })
	local row = find(view, function(n) return n.id == "imgedit-reduced" end)
	assert(row, "reduced row shown")
	local said = find(row, function(n) return n.kind == "text" and type(n[1]) == "string" end)
	assert(said and string.find(said[1], "1500") and string.find(said[1], "3000") and string.find(said[1], "kept"), said and said[1])
	local full = Sheet.Sheet({ ctx = ctx, did = "d1", op = "cutout", ids = { "photo" },
		info = { localImage = false, layers = { { id = "photo", key = "k1", w = 1600, h = 1200, apply_w = 1600, apply_h = 1200, editable = true } } },
		on_jobs = function() end, close = function() end })
	assert(not find(full, function(n) return n.id == "imgedit-reduced" end), "no label at full size")
end)

test("a failed edit is listed with Retry and Dismiss", function()
	local real = service.call
	service.call = function(self, name, args)
		if name == "imgedit_retry" then
			table.insert(calls, { name = name, args = args })
			return { after = function(_p, ok) ok({ ticket = "t-again", did = "d1", op = "cutout", status = "queued", retry_of = args.ticket }) end }
		end
		return real(self, name, args)
	end
	states["design-lab.imgedit.jobs"]:set({}) -- (earlier tests left jobs)
	Ext.track(ctx, { { ticket = "t-bad", did = "d1", layer = "photo", op = "cutout", status = "failed", error = "The image model stopped" } })
	local sec = Ext.inspector(ctx, { "photo" })
	local retry = find(sec, function(n) return n.kind == "kit.icon_btn" and n.o.label == "Retry on the current image" end)
	assert(retry, "retry button")
	assert(find(sec, function(n) return n.kind == "text" and type(n[1]) == "string" and string.find(n[1], "image model stopped") end))
	retry.o.on_click()
	local list = states["design-lab.imgedit.jobs"]:peek()
	local tickets = {}
	for _, j in list do tickets[j.ticket] = j.status end
	-- (the stand-in status poll answers "failed" for every ticket)
	assert(tickets["t-again"] ~= nil and tickets["t-bad"] == nil, "retried job replaces the failed one")
	assert(calls[#calls].name == "imgedit_status" or calls[#calls].name == "imgedit_retry")
	Ext.track(ctx, { { ticket = "t-bad2", did = "d1", layer = "photo", op = "replace", status = "conflict", error = "The layer changed" } })
	sec = Ext.inspector(ctx, { "photo" })
	find(sec, function(n) return n.kind == "kit.icon_btn" and n.o.label == "Dismiss" end).o.on_click()
	for _, j in states["design-lab.imgedit.jobs"]:peek() do assert(j.ticket ~= "t-bad2", "dismissed") end
	service.call = real
end)

print(`imgedit tab: {n_ok} passed, {n_fail} failed`)
if n_fail > 0 then error("failures") end
