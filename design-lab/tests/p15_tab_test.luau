local SavedNames = (function() for _, f in { function() return require("../overlay/engine/saved_names") end, function() return require("./saved_names") end, function() return require("./engine/saved_names") end, function() return require("../engine/saved_names") end, function() return require("../build/design-lab/engine/saved_names") end } do local ok, m = pcall(f) if ok then return m end end error("saved_names not found") end)()
-- luau design-lab/tests/p15_tab_test.luau -a "$(cat design-lab/overlay/tab/ext/p15_shaders.luau)"
-- Lane 15's inspector section and palette actions against a stub ui, Kit
-- and service: generated controls, one edit per change, conversion,
-- removal, the add menu, the source editor and keyboard (palette) access.
local src = ...
assert(type(src) == "string" and #src > 0, "pass tab/ext/p15_shaders.luau with -a")

local timers = {}
local function flush()
	while #timers > 0 do
		local t = table.remove(timers, 1)
		t()
	end
end
local function state(v: any): any
	local s = { v = v }
	function s:get() return self.v end
	function s:peek() return self.v end
	function s:set(x: any) self.v = x end
	return s
end
local function el(kind: string)
	return function(p: any)
		p = p or {}
		p.kind = kind
		return p
	end
end
local picked = nil
local ui = {
	div = el("div"), row = el("row"), column = el("column"), text = el("text"), scroll = el("scroll"),
	image = el("image"), textarea = el("textarea"), slider = el("slider"), button = el("button"),
	menu = el("menu"), modal = el("modal"),
	use_state = state,
	toggle = function(s) return function() s:set(not s:peek()) end end,
	component = function(fn) return function(props) return fn(props) end end,
	presence = function(value, build, _opts)
		local v = if type(value) == "function" then value() else value
		return { kind = "presence", child = build(v) }
	end,
	after = function(_ms, fn) table.insert(timers, fn); return function() end end,
	on_cleanup = function() end,
	decode_image = function(_b) return { after = function(_s, ok) ok({ bitmap = true }) end } end,
	open_files = function() return { after = function(_s, ok) ok({ picked }) end } end,
	read_file = function(f) return { after = function(_s, ok) ok(f.text) end } end,
}
local made = {}
local function kit(kind: string)
	return function(_L, o, extra, body)
		local n = { kind = kind, o = o, extra = extra, body = body }
		if type(o) == "table" and o.id then made[o.id] = n end
		return n
	end
end
local Kit = {
	icon = function(name) return { kind = "icon", name = name } end,
	icon_btn = kit("icon_btn"), button = kit("button"), num = kit("num"), check = kit("check"),
	field = kit("field"), swatch = function() return { kind = "swatch" } end,
	menu_item = kit("menu_item"), menu_head = function(_L, t) return { kind = "head", t = t } end,
	menu_sep = function() return { kind = "sep" } end,
	pop_style = function() return { bg = "card" } end,
	section = function(_L, title, actions, body) return { kind = "section", title = title, actions = actions, body = body } end,
}

-- The service.
local calls = {}
local reply = {}
local svc = {
	call = function(_s, name, args)
		table.insert(calls, { name = name, args = args })
		local r = reply[name]
		if type(r) == "function" then r = r(args) end
		return { after = function(_p, ok, fail)
			if type(r) == "table" and r.__fail then
				if fail then fail(r.__fail) end
			else
				ok(r)
			end
		end }
	end,
	on = function() return function() end end,
}
local function load()
	local mod = assert(loadstring(src))
	setfenv(mod, setmetatable({ require = function(name: string)
		if name == "../pointer" then return { ui = ui } end
		if name == "../kit" then return Kit end
		if name == "../look" then return { UI = "Rubik", FIELD = "Rubik" } end
		if name == "../../zeron" then return function() return { service = function() return svc end } end end
		if name == "../draw" then return { images = {}, want = function() end } end
		error("unexpected require " .. name)
	end }, { __index = getfenv() }))
	return mod()
end
local Ext = load()

local function find(node: any, pred: (any) -> boolean, depth: number?): any
	if type(node) ~= "table" or (depth or 0) > 60 then return nil end
	if pred(node) then return node end
	for _, v in node do
		if type(v) == "table" then
			local hit = find(v, pred, (depth or 0) + 1)
			if hit then return hit end
		end
	end
	return nil
end
local function by_id(node: any, id: string): any
	return find(node, function(n) return n.id == id or (type(n.o) == "table" and n.o.id == id) end)
end

local KEY = "0123456789abcdef"
local fill = { type = "image", url = "lab:custom/" .. KEY, mode = "stretch",
	[SavedNames.KEY] = { as = "lab:custom/" .. KEY, shader = { type = "shader", url = "shaders/glow.glsl", uniforms = { u_speed = 1 } } } }
local info = {
	version = 3, kind = "frame", image = false,
	fill = { { type = "color", color = "#fff" }, fill },
	effect = nil,
	pictures = { { url = "photo.png", key = "k1", name = "photo.png" } },
	used = { { kind = "custom", id = KEY, name = "glow", path = "shaders/glow.glsl" } },
	layers = { {
		where = "fill", index = 2, key = KEY, enabled = true, path = "shaders/glow.glsl", values = { u_speed = 1 },
		errors = {}, time = 2,
		uniforms = {
			{ name = "u_resolution", kind = "resolution" },
			{ name = "u_speed", kind = "float", label = "Speed", min = 0, max = 2, default = 0.5 },
			{ name = "u_glow", kind = "bool", label = "Glow", default = true },
			{ name = "u_tint", kind = "color", label = "Tint", default = "#ff8800" },
			{ name = "u_off", kind = "vec", label = "Offset", dims = 2, default = { 0, 0 } },
			{ name = "u_pic", kind = "sampler", label = "Picture" },
			{ name = "u_in", kind = "sampler", label = "Content", fixed = true, default = (SavedNames.SAMPLER_PREFIX .. "object") },
			{ name = "u_shape", kind = "sdf", label = "Shape" },
		},
	} },
}
local function deep(v: any): any
	if type(v) ~= "table" then return v end
	local o = {}
	for k, x in v do o[k] = deep(x) end
	return o
end
reply.shader_info = function() return deep(info) end
reply.shader_suggest = { shaders = { { id = "shader/aurora", title = "Aurora" } } }

local edits, toasts = {}, {}
local ctx = {
	L = { fg = "fg", pre = "pre", card = "card", field = "field", danger = "danger" },
	source = { did = "d1", edit = function(ops, label, opts)
		table.insert(edits, { ops = ops, label = label, opts = opts })
		if opts and opts.done then opts.done(true) end
	end, roots = { peek = function() return {} end } },
	selection = function() return { "n1" } end,
	toast = function(t, b, tone) table.insert(toasts, { t = t, b = b, tone = tone }) end,
}

local passed = 0
local function test(name: string, fn: () -> ())
	edits, toasts, calls, made = {}, {}, {}, {}
	local ok, e = pcall(fn)
	if not ok then error(name .. ": " .. tostring(e), 0) end
	passed += 1
end

test("no section for none or several layers", function()
	assert(Ext.inspector(ctx, {}) == nil)
	assert(Ext.inspector(ctx, { "a", "b" }) == nil)
end)

test("the section generates controls from metadata", function()
	local tree = Ext.inspector(ctx, { "n1" })
	assert(tree.id == "shader-panel")
	local section = find(tree, function(n) return n.kind == "section" end)
	assert(section and section.title == "Shader")
	assert(by_id(tree, "shader-slider-u_speed").min == 0, "a slider for ranged floats")
	assert(made["shader-u-u_speed"].kind == "num")
	assert(made["shader-u-u_glow"].kind == "check")
	assert(made["shader-u-u_tint"].kind == "field")
	assert(made["shader-u-u_off-1"] and made["shader-u-u_off-2"], "a field per vector axis")
	assert(by_id(tree, "shader-u-u_pic").kind == "button", "a texture picker")
	assert(by_id(tree, "shader-u-u_resolution") == nil, "automatic uniforms have no control")
	assert(made["shader-time-2"] and made["shader-still-2"], "still time and update")
	for _, id in { "shader-edit-fill-2", "shader-convert-fill-2", "shader-toggle-fill-2", "shader-remove-fill-2", "shader-add" } do
		assert(made[id] and made[id].o.label, id .. " has a label")
	end
	assert(calls[1].name == "shader_info" and calls[1].args.id == "n1" and calls[1].args.did == "d1")
end)

test("a value change is one edit of the whole fill list", function()
	local tree = Ext.inspector(ctx, { "n1" })
	made["shader-u-u_speed"].o.set(1.25)
	assert(#edits == 1 and edits[1].label == "Shader values")
	local op = edits[1].ops[1]
	assert(op.op == "update" and op.id == "n1")
	assert(op.props.fill[2][SavedNames.KEY].shader.uniforms.u_speed == 1.25)
	assert(op.props.fill[1].type == "color", "other fills stay")
	assert(info.fill[2][SavedNames.KEY].shader.uniforms.u_speed == 1, "the reply is not mutated")
	-- a slider drag commits once, at rest, joined
	local slider = by_id(tree, "shader-slider-u_speed")
	slider.on_change(0.3); slider.on_change(0.4); slider.on_change(0.5)
	flush()
	assert(#edits == 2 and edits[2].opts.join == true)
	assert(edits[2].ops[1].props.fill[2][SavedNames.KEY].shader.uniforms.u_speed == 0.5)
	made["shader-u-u_glow"].o.set(false)
	assert(edits[3].ops[1].props.fill[2][SavedNames.KEY].shader.uniforms.u_glow == false)
	made["shader-u-u_tint"].o.commit("0F0")
	assert(edits[4].ops[1].props.fill[2][SavedNames.KEY].shader.uniforms.u_tint == "#00ff00")
	made["shader-u-u_tint"].o.commit("nope")
	assert(#edits == 4 and toasts[1].tone == "danger")
	made["shader-u-u_off-2"].o.set(7)
	assert(edits[5].ops[1].props.fill[2][SavedNames.KEY].shader.uniforms.u_off[2] == 7)
end)

test("texture picker offers inputs and pictures", function()
	local tree = Ext.inspector(ctx, { "n1" })
	local menu = find(tree, function(n) return n.kind == "menu" and n.label == "Picture" end)
	local labels = {}
	for _, row in menu do
		if type(row) == "table" and row.kind == "menu_item" then labels[row.o.label] = row.o end
	end
	assert(labels["Fills below"] and labels["Background"] and labels["photo.png"] and labels["None"])
	labels["photo.png"].on_click()
	assert(edits[1].ops[1].props.fill[2][SavedNames.KEY].shader.uniforms.u_pic == "photo.png")
end)

test("convert, hide and remove", function()
	Ext.inspector(ctx, { "n1" })
	made["shader-convert-fill-2"].o.on_click()
	local props = edits[1].ops[1].props
	assert(#props.fill == 1 and props.effect[1].type == "shader" and props.effect[1].labKey == KEY)
	assert(props.effect[1].uniforms.u_speed == 1, "values carry over")
	made["shader-toggle-fill-2"].o.on_click()
	assert(edits[2].ops[1].props.fill[2].enabled == false and edits[2].label == "Hide shader")
	made["shader-remove-fill-2"].o.on_click()
	assert(#edits[3].ops[1].props.fill == 1 and edits[3].label == "Remove shader fill")
end)

test("add menu: import, new, current file, gallery", function()
	local tree = Ext.inspector(ctx, { "n1" })
	local menu = find(tree, function(n) return n.kind == "menu" and n.label == "Add shader" end)
	local rows = {}
	for _, row in menu do
		if type(row) == "table" and row.kind == "menu_item" then rows[row.o.label] = row.o end
	end
	assert(rows["Import GLSL file"] and rows["Import GLSL file as effect"] and rows["New shader"] and rows["glow"] and rows["Aurora"])
	reply.shader_store = function(a)
		if string.find(a.source, "broken", 1, true) then return { errors = { { line = 4, message = "Add a void main() entry point" } } } end
		return { key = "fedcba9876543210", path = "shaders/x.glsl", errors = {} }
	end
	picked = { name = "wave.glsl", text = "void main(){ gl_FragColor = vec4(1.0); }" }
	rows["Import GLSL file"].on_click()
	assert(edits[1].label == "Add shader fill")
	local added = edits[1].ops[1].props.fill[3]
	assert(added.url == "lab:custom/fedcba9876543210" and added[SavedNames.KEY].as == added.url and added.mode == "stretch")
	picked = { name = "broken.glsl", text = "// broken" }
	rows["Import GLSL file"].on_click()
	assert(#edits == 1 and toasts[1].b == "Line 4: Add a void main() entry point")
	picked = { name = "notes.txt", text = "x" }
	rows["Import GLSL file"].on_click()
	assert(#edits == 1 and toasts[2].t == "Choose a .glsl or .frag file")
	picked = { name = "wave.glsl", text = "void main(){ gl_FragColor = vec4(1.0); }" }
	rows["Import GLSL file as effect"].on_click()
	assert(edits[2].label == "Add shader effect" and edits[2].ops[1].props.effect[1].labKey == "fedcba9876543210")
	reply.shader_library_fill = { fill = { type = "image", url = "lab:shader/aurora" } }
	rows["Aurora"].on_click()
	assert(edits[3].ops[1].props.fill[3].url == "lab:shader/aurora")
	rows["glow"].on_click()
	assert(edits[4].ops[1].props.fill[3].url == "lab:custom/" .. KEY)
	flush()
end)

test("source editor compiles and applies a new key", function()
	reply.shader_source = { source = "void main(){ gl_FragColor = vec4(1.0); }" }
	reply.shader_store = { key = "aaaaaaaaaaaaaaaa", path = "shaders/glow.glsl", errors = {} }
	reply.live_frame = { base64 = "iVBORw0KGgo" }
	local tree = Ext.inspector(ctx, { "n1" })
	made["shader-edit-fill-2"].o.on_click()
	local modal = find(tree, function(n) return n.kind == "modal" end)
	assert(modal.open:peek() == true, "the editor opened")
	local body = modal.build()
	local area = by_id(body, "shader-source")
	assert(area.value() == reply.shader_source.source)
	flush() -- first check
	local compile
	for _, c in calls do
		if c.name == "live_frame" then compile = c.args end
	end
	assert(compile and compile.compile == true and compile.id == "custom/aaaaaaaaaaaaaaaa")
	assert(#edits == 0, "nothing applied until Apply (or Apply as you type)")
	made["shader-apply"].o.on_click()
	assert(#edits == 1 and edits[1].label == "Edit shader source")
	local p = edits[1].ops[1].props.fill[2]
	assert(p.url == "lab:custom/aaaaaaaaaaaaaaaa" and p[SavedNames.KEY].as == p.url)
	assert(p[SavedNames.KEY].shader.uniforms.u_speed == 1, "values stay")
	assert(modal.open:peek() == false, "Apply closes")
	-- compile errors show as diagnostics, nothing applied
	reply.live_frame = { error = "Unable to play this shader", kind = "failed", diagnostics = { { line = 1, message = "'x' : undeclared identifier" } } }
	made["shader-edit-fill-2"].o.on_click()
	body = modal.build()
	edits = {}
	made["shader-apply"].o.on_click()
	assert(#edits == 0, "a shader that does not compile is not applied")
	assert(modal.open:peek() == true, "the editor stays open with the diagnostics")
end)

test("palette actions give keyboard access", function()
	local added = {}
	Ext.actions(ctx, function(a) table.insert(added, a) end)
	local labels = {}
	for _, a in added do
		assert(a.section == "Paint" and type(a.run) == "function" and a.icon)
		labels[a.label] = a
	end
	assert(labels["Import GLSL shader as fill"] and labels["Import GLSL shader as effect"] and labels["Add new shader fill"] and labels["Update shader stills"])
	assert(labels["Add new shader fill"].why() == nil)
	reply.shader_store = { key = "bbbbbbbbbbbbbbbb", path = "shaders/shader.glsl", errors = {} }
	labels["Add new shader fill"].run()
	assert(edits[1].label == "Add shader fill" and edits[1].ops[1].props.fill[3].url == "lab:custom/bbbbbbbbbbbbbbbb")
	local none = table.clone(ctx)
	none.selection = function() return {} end
	local added2 = {}
	Ext.actions(none, function(a) table.insert(added2, a) end)
	assert(added2[1].why() == "Select one layer")
	-- a still needs the layer on the board
	labels["Update shader stills"].run()
	assert(toasts[1].t == "Could not update the still")
end)

test("out-of-date stills are drawn again once, joined, for fills and stacks", function()
	local LIVE = "custom/" .. KEY .. "\n\n{\"@h\":10,\"@w\":20}"
	local STACK = "custom/" .. KEY .. "+cccccccccccccccc\n\n{\"@h\":10,\"@w\":20}|{}"
	local roots = { { nodes = {
		{ id = "n1", fill = { { k = "color" }, { k = "image", live = LIVE, labStale = true } } },
		{ id = "n1~fx", fxo = "n1", fill = { { k = "image", live = "filter/1-2/" .. STACK, labStale = true } } },
	} } }
	local c2 = table.clone(ctx)
	c2.source = table.clone(ctx.source)
	c2.source.roots = { peek = function() return roots end }
	local fx = { { type = "blur" }, { type = "shader", labKey = KEY, url = "a.glsl" }, { type = "shader", labKey = "cccccccccccccccc" } }
	local withFx = deep(info)
	withFx.effect = fx
	table.insert(withFx.layers, { where = "effect", index = 2, key = KEY, enabled = true, head = true, values = {}, errors = {}, uniforms = {} })
	table.insert(withFx.layers, { where = "effect", index = 3, key = "cccccccccccccccc", enabled = true, values = {}, errors = {}, uniforms = {} })
	local old = reply.shader_info
	reply.shader_info = function() return deep(withFx) end
	reply.live_frame = { base64 = "iVBORw0KGgoSTILL" }
	reply.shader_still = function(a) return { url = "lab:custom/" .. a.key .. ".pic-" .. string.sub(a.id, 1, 3) } end
	flush() -- (what earlier tests left scheduled)
	calls, edits = {}, {}
	local tree = Ext.inspector(c2, { "n1" })
	flush()
	-- the fill first, one layer a pass
	local stills = {}
	for _, c in calls do
		if c.name == "live_frame" then table.insert(stills, c.args) end
	end
	assert(#stills >= 1 and stills[1].id == "custom/" .. KEY and stills[1].still == true and stills[1].time == 2, "the fill's still")
	local e1 = edits[1]
	assert(e1 and e1.label == "Shader still" and e1.opts.join == true, "joined to the change that made it stale")
	local sc
	for _, c in calls do
		if c.name == "shader_still" then sc = sc or c.args end
	end
	assert(sc and sc.id == LIVE, "the still is signed with its look")
	-- then the stack, on its first shader effect, with every key in the id
	local stackEdit
	for _, e in edits do
		if e.ops[1].props.effect then stackEdit = e end
	end
	assert(stackEdit, "the stack's still")
	local list = stackEdit.ops[1].props.effect
	assert(list[2].labStill and list[2].labTime == 0 and list[3].labStill == nil and list[1].type == "blur", "on the head only")
	local sawStack = false
	for _, a in stills do
		if a.id == "custom/" .. KEY .. "+cccccccccccccccc" and a.uniforms == "{\"@h\":10,\"@w\":20}|{}" then sawStack = true end
	end
	assert(sawStack, "the whole stack is drawn")
	-- each look is tried once: still stale, nothing new
	local n = #calls
	reply.shader_info = function() return deep(withFx) end
	tree = Ext.inspector(c2, { "n1" })
	flush()
	local again = 0
	for i = n + 1, #calls do
		if calls[i].name == "live_frame" then again += 1 end
	end
	assert(again <= 2, "no retry loop")
	assert(made["shader-still-fx-2"] and made["shader-time-fx-2"] and made["shader-still-fx-3"] == nil, "still controls on the stack head")
	reply.shader_info = old
	local _ = tree
end)

test("replies with JSON null and frozen tables never reach ui state as is", function()
	local NULL = newproxy() -- (the host's JSON null is userdata)
	local function freeze(v: any): any
		if type(v) == "table" and not table.isfrozen(v) then
			for _, x in v do freeze(x) end
			table.freeze(v)
		end
		return v
	end
	local function clean(v: any, where: string)
		local t = type(v)
		assert(t == "nil" or t == "string" or t == "number" or t == "boolean" or t == "table", "ui state got " .. t .. " at " .. where)
		if t == "table" then
			for k, x in v do clean(x, where .. "." .. tostring(k)) end
		end
	end
	-- (a strict state: refuses userdata, freezes what it keeps)
	local strict = function(v: any): any
		clean(v, "init")
		local s = { v = freeze(v) }
		function s:get() return self.v end
		function s:peek() return self.v end
		function s:set(x: any)
			clean(x, "set")
			self.v = if type(x) == "table" then freeze(x) else x
		end
		return s
	end
	local raw = deep(info)
	raw.effect = NULL
	raw.image = NULL
	raw.fill[2][SavedNames.KEY].shader.uniforms.u_off = { 1, NULL }
	raw.fill[2][SavedNames.KEY].labTime = NULL
	raw.layers[1].time = NULL
	raw.layers[1].values.u_tint = NULL
	raw.layers[1].uniforms[2].hint = NULL
	raw.layers[1].uniforms[1].min = NULL
	raw.used[1].path = NULL
	freeze(raw)
	local old, oldSuggest, oldState = reply.shader_info, reply.shader_suggest, ui.use_state
	reply.shader_info = function() return raw end
	reply.shader_suggest = freeze({ shaders = { { id = "shader/aurora", title = "Aurora", warning = NULL } } })
	ui.use_state = strict
	local ok, err = pcall(function()
		for round = 1, 3 do
			-- repeated selection and edits on the same frozen reply
			edits = {}
			local tree = Ext.inspector(ctx, { "n1" })
			flush()
			assert(by_id(tree, "shader-slider-u_speed"), "controls from the summary")
			made["shader-u-u_speed"].o.set(0.25 * round)
			made["shader-u-u_speed"].o.set(0.5 * round)
			flush()
			assert(#edits == 2, "each change is an edit")
			local fill = edits[2].ops[1].props.fill
			clean(fill, "edit")
			assert(fill[2][SavedNames.KEY].shader.uniforms.u_speed == 0.5 * round, "the second change builds on the first")
			assert(fill[2][SavedNames.KEY].shader.uniforms.u_off[1] == 1 and fill[2][SavedNames.KEY].shader.uniforms.u_off[2] == nil, "null left out")
			assert(fill[2][SavedNames.KEY].labTime == nil and fill[2][SavedNames.KEY].as == info.fill[2][SavedNames.KEY].as, "the rest of the paint is kept")
		end
	end)
	reply.shader_info, reply.shader_suggest, ui.use_state = old, oldSuggest, oldState
	if not ok then error(err, 0) end
	assert(table.isfrozen(raw) and raw.effect == NULL, "the reply itself is untouched")
end)

print(`p15_tab_test: {passed} passed`)
