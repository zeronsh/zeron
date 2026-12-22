--!nonstrict
-- tab/thread_panel.luau and tab/ext/p27_feedback.luau under a fake `ui`
-- and service: the Comments tab's filter, unread rows (marked read), missing
-- targets, selection and Apply (direct and on copies) into the composer,
-- Resolve all, revisions with per-change accept and discard, a card's
-- images, Move pin, images for the next reply, the snapshot after a pin is
-- saved, and the palette, context menu and inspector rows.
-- luau design-lab/tests/thread_panel_test.luau -a "$(cat design-lab/overlay/tab/thread_panel.luau)" "$(cat design-lab/overlay/tab/ext/p27_feedback.luau)"

local panel_src, ext_src = ...
assert(type(panel_src) == "string" and type(ext_src) == "string", "pass both sources after -a")

local passed, failed = 0, 0
local function test(name: string, f: () -> ())
	local ok, e = pcall(f)
	if ok then
		passed += 1
		print("ok   " .. name)
	else
		failed += 1
		print("FAIL " .. name .. "\n     " .. tostring(e))
	end
end
local function eq(a: any, b: any, what: string?)
	if a ~= b then
		error(`{what or "value"}: expected {tostring(b)}, got {tostring(a)}`, 2)
	end
end
local function ok(v: any, what: string?)
	if not v then
		error(what or "expected true", 2)
	end
end

-- ── fake ui ──────────────────────────────────────────────────────────────

local after_q = {}
local invoked = {}
local states = {}
local function state(v: any): any
	local s = { v = v }
	function s.get(self)
		return self.v
	end
	function s.peek(self)
		return self.v
	end
	function s.set(self, x)
		self.v = x
	end
	return s
end
local function node(kind: string)
	return function(p: any): any
		p = p or {}
		p.kind = kind
		return p
	end
end
local rendered = {}
local ui: any = {
	state = function(key: string, init: any): any
		if not states[key] then
			states[key] = state(init)
		end
		return states[key]
	end,
	use_state = function(init: any): any
		return state(init)
	end,
	computed = function(f: any): any
		return { get = function()
			return f()
		end, peek = function()
			return f()
		end }
	end,
	component = function(fn: any): any
		return function()
			return fn()
		end
	end,
	presence = function(key: any, build: any, props: any): any
		local k = if type(key) == "function" then key() elseif type(key) == "table" then key:get() else key
		return { kind = "presence", build(k), props = props }
	end,
	show = function(cond: any, n: any): any
		return { kind = "show", on = cond(), n }
	end,
	each = function(list: any, fn: any): any
		local out = { kind = "each" }
		for _, e in list:get() do
			table.insert(out, fn(e))
		end
		return out
	end,
	after = function(_ms: number, f: any)
		table.insert(after_q, f)
	end,
	invoke = function(name: string, data: any)
		table.insert(invoked, { name = name, data = data })
	end,
	open_files = function(_o: any): any
		return { after = function(_self, okf: any)
			okf({ { name = "/x/ref-a.png" }, { name = "/x/ref-b.png" } })
		end }
	end,
	decode_image = function(_b: string): any
		return { after = function(_self, okf: any)
			okf({ bitmap = true })
		end }
	end,
	render_canvas = function(draw: any, o: any): any
		rendered[#rendered + 1] = o
		draw({})
		return { after = function(_self, okf: any)
			okf("PNGDATA")
		end }
	end,
}
for _, k in { "div", "row", "column", "button", "text", "scroll", "image", "svg" } do
	ui[k] = node(k)
end
local function flush()
	for _ = 1, 20 do
		if #after_q == 0 then
			return
		end
		local q = after_q
		after_q = {}
		for _, f in q do
			f()
		end
	end
end

-- ── fake modules ─────────────────────────────────────────────────────────

local calls = {}
local listeners: { [string]: { (any) -> () } } = {}
local replies: { [string]: any } = {}
local service = {
	call = function(_self, name: string, args: any): any
		table.insert(calls, { name = name, args = args })
		return { after = function(_p, okf: any, failf: any)
			local r = replies[name]
			if type(r) == "function" then
				r = r(args)
			end
			if r == "fail" then
				if failf then
					failf("bad_params: nope")
				end
			elseif okf then
				okf(r or {})
			end
		end }
	end,
	on = function(_self, name: string, f: (any) -> ())
		listeners[name] = listeners[name] or {}
		table.insert(listeners[name], f)
		return function() end
	end,
}
local function fire(name: string, e: any)
	for _, f in listeners[name] or {} do
		f(e)
	end
	flush()
end
local toasts = {}
local z = {
	service = function()
		return service
	end,
	toast = function(t: string)
		table.insert(toasts, t)
	end,
	open = function() end,
}
local function icon(name: string): any
	return { kind = "icon", name = name }
end
local Kit = {
	icon = icon,
	tip = function(_L, s)
		return s
	end,
	seg = function(_L, o: any): any
		local r = { kind = "seg" }
		for _, opt in o.options do
			table.insert(r, { kind = "button", id = "seg-" .. tostring(opt.value), label = opt.label, on_click = function()
				o.commit(opt.value)
			end })
		end
		return r
	end,
	button = function(_L, o: any): any
		return { kind = "button", id = o.id, label = o.label, on_click = o.on_click, disabled = o.disabled }
	end,
	icon_btn = function(_L, o: any): any
		return { kind = "button", id = o.id, label = o.label, on_click = o.on_click }
	end,
	empty = function(_L, o: any): any
		return { kind = "empty", title = o.title, body = o.body }
	end,
	section = function(_L, title: string, _a: any, body: any): any
		return { kind = "section", title = title, body }
	end,
}
local CM = {
	count_open = function(list: any): number
		local n = 0
		for _, t in list do
			if not t.resolved then
				n += 1
			end
		end
		return n
	end,
	groups = function(list: any, names: any, _first: any, resolved: any): any
		local by, order = {}, {}
		for _, t in list do
			if resolved or not t.resolved then
				if not by[t.screen] then
					by[t.screen] = { screen = t.screen, name = names[t.screen] or "Not in the Design", items = {} }
					table.insert(order, by[t.screen])
				end
				table.insert(by[t.screen].items, t)
			end
		end
		return order
	end,
	-- (as base tab/comments.luau M.who)
	who = function(c: any, chat_title: any): string
		if c.author == "Agent" then
			local t = chat_title and c.chat and chat_title(c.chat)
			return if t and t ~= "" then `Agent · {t}` else "Agent"
		end
		return if type(c.author) == "string" and c.author ~= "" then c.author else "You"
	end,
	ago = function(): string
		return "now"
	end,
}
local Draw = {
	ensure = function(_k, f)
		f()
	end,
	picture_keys = function()
		return {}
	end,
	draw_root = function() end,
}
local Assets = {
	read_base64 = function(f: any, done: any)
		done("B64:" .. tostring(f.name))
	end,
}
local Guard = {
	service = function(s)
		return s
	end,
}
local L = setmetatable({}, { __index = function(_t, k)
	return "#" .. tostring(k)
end })

local function load(src: string, name: string, mods: { [string]: any }): any
	local f = assert(loadstring(src, "=" .. name))
	setfenv(f, setmetatable({ require = function(name: string)
		local m = mods[name]
		if m == nil then
			error("unexpected require " .. name)
		end
		return m
	end, print = function() end }, { __index = getfenv() }))
	return f()
end

local Panel = load(panel_src, "thread_panel", {
	["./pointer"] = { ui = ui }, ["./kit"] = Kit, ["./look"] = { UI = "Inter" }, ["./comments"] = CM,
	["./guard"] = Guard, ["./assets"] = Assets, ["./draw"] = Draw, ["../zeron"] = function()
		return z
	end,
})
local Ext = load(ext_src, "p27_feedback", { ["../pointer"] = { ui = ui }, ["../thread_panel"] = Panel })

-- ── tree helpers ─────────────────────────────────────────────────────────

local function find(n: any, id: string): any?
	if type(n) ~= "table" then
		return nil
	end
	if n.id == id then
		return n
	end
	for _, c in n do
		if type(c) == "table" then
			local hit = find(c, id)
			if hit then
				return hit
			end
		end
	end
	return nil
end
local function texts(n: any, out: { string }?): { string }
	out = out or {}
	if type(n) ~= "table" then
		return out
	end
	if n.kind == "text" and type(n[1]) == "string" then
		table.insert(out, n[1])
	end
	if (n.kind == "button" or n.kind == "empty") and type(n.label or n.title) == "string" then
		table.insert(out, n.label or n.title)
	end
	for _, c in n do
		if type(c) == "table" then
			texts(c, out)
		end
	end
	return out
end
local function has_text(n: any, s: string): boolean
	for _, t in texts(n) do
		if string.find(t, s, 1, true) then
			return true
		end
	end
	return false
end
local function click(n: any, id: string)
	local b = find(n, id)
	assert(b and b.on_click, "no button " .. id)
	b.on_click()
	flush()
end
local function last(name: string): any?
	for i = #calls, 1, -1 do
		if calls[i].name == name then
			return calls[i].args
		end
	end
	return nil
end

-- ── a board ──────────────────────────────────────────────────────────────

local threads = {
	{ id = "t1", n = 1, screen = "home", node = "title", nx = 1, ny = 1, x = 10, y = 10, text = "Bigger", author = "You", replies = {}, resolved = false },
	{ id = "t2", n = 2, screen = "home", x = 20, y = 20, text = "Guest note", author = "Dana (guest, unverified)", replies = { { id = "r1", text = "ok", author = "Agent" } }, resolved = false },
	{ id = "t3", n = 3, screen = "gone", x = 1, y = 1, text = "Old screen", author = "You", replies = {}, resolved = false },
	{ id = "t4", n = 4, screen = "home", x = 5, y = 5, text = "Done", author = "You", replies = {}, resolved = true },
}
replies.feedback_state = {
	threads = {
		{ id = "t1", files = { { id = "f1", key = "k1", name = "ref.png", kind = "reference" } }, snapshot = { id = "s1", key = "ks" } },
		{ id = "t2", unread = true, replyFiles = { r1 = { { id = "f2", key = "k2", name = "r.png" } } } },
		{ id = "t3", missing = "screen" },
		{ id = "t4" },
	},
	unread = 1,
	revisions = {
		{ rid = "r1", screen = "home", copy = "home2", screenName = "Home", copyName = "Home revision", changes = {
			{ key = "changed:title", kind = "changed", summary = "Title: content", props = { { key = "content", before = "Hi", after = "Welcome", text = "content: Hi → Welcome" } }, kept = { "fill" } },
			{ key = "added:n1", kind = "added", summary = "Added Badge" },
		} },
	},
}
replies.feedback_brief = function(args: any): any
	return { prompt = "BRIEF " .. (args.mode or "?"), threads = args.ids or { "t1", "t2", "t3" }, revisions = {} }
end
replies.comment_bulk = function(args: any): any
	return { count = if args.ids then #args.ids else 3 }
end
replies.feedback_accept = { accepted = 1 }
replies.image_get = { base64 = "AAAA" }

local source = {
	did = "D1", name = "Checkout",
	comments = state(threads),
	selection = state({}),
	roots = state({ { id = "home", nodes = { { box = { x = 0, y = 0, w = 390, h = 844 } } } } }),
}
local open = state(nil)
local resolved = state(false)
local armed, restored = 0, 0
local pin_tool = { arm = function()
	armed += 1
end, restore = function()
	restored += 1
end, session = function()
	return "chat-9"
end }
local canvas = { zoomed = {} }
function canvas.zoom_to_node(id)
	table.insert(canvas.zoomed, "node:" .. id)
end
function canvas.zoom_to_root(id)
	table.insert(canvas.zoomed, "root:" .. id)
end
local fb = Panel.new({
	source = source, did = "D1", pin_tool = pin_tool, cmt = { open = open, resolved = resolved },
	api = function()
		return canvas
	end,
	toast = function(t)
		table.insert(toasts, t)
	end,
})
flush()

-- (the fake ui keeps no per-component state: drain what a build queued)
local function list(): any
	local n = fb.List({
		L = L, prefix = "left-comments", list = source.comments,
		names = function()
			return { home = "Home" }
		end,
		first = function()
			return nil
		end,
		resolved = resolved,
		picked = function()
			return open:peek()
		end,
		pick = function(t)
			open:set(t.id)
		end,
	})
	flush()
	return n
end

test("loads the board's feedback state", function()
	eq(last("feedback_state").did, "D1")
	eq(fb.unread_count(), 1)
	eq(Panel.by_did.D1, fb)
end)

test("list: open rows, unread lit then marked read, missing target, attachments", function()
	calls = {}
	local n = list()
	ok(find(n, "left-comments-row-1") and find(n, "left-comments-row-2") and find(n, "left-comments-row-3"), "open rows")
	eq(find(n, "left-comments-row-4"), nil, "resolved row hidden")
	ok(find(n, "left-comments-unread-2"), "unread dot")
	ok(has_text(n, "Target no longer exists"), "missing target chip")
	ok(has_text(n, "1 reply"), "reply count")
	ok(has_text(n, "Apply all (3)"), "apply all")
	flush()
	local seen = last("comment_seen")
	ok(seen and seen.ids[1] == "t2", "unread rows marked read")
end)

test("filter: Resolved shows resolved ones and Reopen", function()
	local n = list()
	click(n, "seg-resolved")
	eq(resolved:peek(), true)
	n = list()
	ok(find(n, "left-comments-row-4"))
	eq(find(n, "left-comments-row-1"), nil)
	ok(find(n, "left-comments-reopen-4"))
	click(n, "left-comments-reopen-4")
	eq(last("comment_bulk").action, "reopen")
	eq(last("comment_bulk").ids[1], "t4")
	resolved:set(false)
end)

test("apply: selected thread into the chat composer, then all on copies", function()
	invoked = {}
	local n = list()
	click(n, "left-comments-select-1")
	n = list()
	ok(has_text(n, "Apply selected (1)"))
	click(n, "left-comments-apply-run")
	local b = last("feedback_brief")
	eq(b.ids[1], "t1")
	eq(b.mode, "direct")
	local ins = nil
	for _, i in invoked do
		if i.name == "zeron.compose.insert" then
			ins = i.data
		end
	end
	ok(ins and ins.text == "BRIEF direct" and ins.session == "chat-9", "brief in this chat's composer")
	n = list()
	ok(has_text(n, "Apply all (3)"), "selection cleared after apply")
	click(n, "seg-copies")
	n = list()
	ok(has_text(n, "Apply all on copies (3)"))
	click(n, "left-comments-apply-run")
	eq(last("feedback_brief").mode, "copies")
	eq(last("feedback_brief").ids, nil, "all open threads")
	fb.mode:set("direct")
end)

test("row actions: apply one, resolve one, resolve all, mark all read, markers, refresh", function()
	local n = list()
	click(n, "left-comments-apply-2")
	eq(last("feedback_brief").ids[1], "t2")
	click(n, "left-comments-resolve-1")
	eq(last("comment_bulk").ids[1], "t1")
	click(n, "left-comments-resolve-all")
	eq(last("comment_bulk").action, "resolve")
	eq(last("comment_bulk").ids, nil)
	ok(table.find(toasts, "3 comments resolved"), "toast counts")
	click(n, "left-comments-read-all")
	eq(last("comment_seen").ids, nil)
	eq(fb.markers_hidden(), false)
	click(n, "left-comments-markers")
	eq(fb.markers_hidden(), true)
	click(n, "left-comments-markers")
	calls = {}
	click(n, "left-comments-refresh")
	ok(last("feedback_state"))
end)

test("jump: a row reveals its layer (page first), the Screen when the layer is gone", function()
	canvas.zoomed = {}
	local n = list()
	click(n, "left-comments-item-1")
	eq(open:peek(), "t1")
	eq(last("reveal").id, "title")
	eq(canvas.zoomed[1], "node:title")
	click(n, "left-comments-item-3")
	eq(#canvas.zoomed, 1, "a gone Screen isn't zoomed to")
end)

test("revisions: uncheck a change, accept selected, accept all, discard", function()
	local n = list()
	ok(find(n, "left-comments-revision-r1"))
	ok(has_text(n, "content:") and has_text(n, "Hi") and has_text(n, "Welcome"))
	ok(not has_text(n, "content: Hi → Welcome"), "no arrow typed as text")
	ok(has_text(n, "Yours kept: fill"), "a conflict says the person's newer edit stays")
	click(n, "left-comments-change-check-2-r1")
	n = list()
	click(n, "left-comments-rev-accept-r1")
	local a = last("feedback_accept")
	eq(#a.keys, 1)
	eq(a.keys[1], "changed:title")
	click(n, "left-comments-rev-accept-all-r1")
	eq(last("feedback_accept").keys, "all")
	click(n, "left-comments-rev-discard-r1")
	eq(last("feedback_close").remove, true)
	click(n, "left-comments-rev-keep-r1")
	eq(last("feedback_close").remove, false)
	click(n, "left-comments-rev-copy-r1")
	eq(canvas.zoomed[#canvas.zoomed], "root:home2")
end)

test("card: snapshot and images, add, remove, open large; reply images; move pin", function()
	local t1 = threads[1]
	local co = { L = L, prefix = "board-comment" }
	local n = fb.thread_extra(co, t1)
	ok(find(n, "board-comment-snapshot"), "snapshot thumb")
	ok(find(n, "board-comment-file-1"), "reference thumb")
	click(n, "board-comment-add-image")
	local att = {}
	for _, c in calls do
		if c.name == "comment_attach" and c.args.comment == "t1" then
			table.insert(att, c.args)
		end
	end
	ok(#att >= 2, "both picked files attached")
	eq(att[1].base64, "B64:/x/ref-a.png")
	click(n, "board-comment-file-1-remove")
	eq(last("comment_detach").id, "f1")
	-- images for the next reply, sent with it
	calls = {}
	click(n, "board-comment-reply-image")
	eq(#fb.pending.t1, 2)
	fb.after_reply(t1)(true, { id = "r9" })
	flush()
	eq(last("comment_attach").comment, "r9")
	eq(fb.pending.t1, nil)
	-- reply files on another card
	local n2 = fb.thread_extra(co, threads[2])
	ok(find(n2, "board-comment-reply-file-r1-1"))
	-- move
	click(n, "board-comment-move")
	eq(fb.moving:peek(), "t1")
	eq(armed, 1)
	ok(fb.move_press({ screen = "home", x = 50, y = 60, node = "title", nx = 2, ny = 3 }))
	local mv = last("comment_move")
	eq(mv.id, "t1")
	eq(mv.x, 50)
	eq(fb.moving:peek(), nil)
	eq(fb.move_press({ screen = "home", x = 1, y = 1 }), false, "not moving now")
	click(n, "board-comment-move")
	ok(fb.cancel_move())
	eq(fb.moving:peek(), nil)
	-- apply from the card
	click(n, "board-comment-apply-copy")
	eq(last("feedback_brief").mode, "copies")
end)

test("capture: the exact selection and the target's appearance after a save", function()
	calls = {}
	rendered = {}
	fb.capture({ loc = { screen = "home" }, rect = { x = 20, y = 30, w = 100, h = 40 }, snap = { selection = { { id = "title" }, { id = "cta" } } } }, { id = "t9" })
	flush()
	local ctx = last("comment_context")
	eq(ctx.id, "t9")
	eq(ctx.selection[2], "cta")
	eq(#rendered, 1)
	eq(rendered[1].x, 4, "padded, inside the Screen")
	eq(rendered[1].w or rendered[1].width, 132)
	local snap = last("comment_attach")
	eq(snap.kind, "snapshot")
	eq(snap.base64, "PNGDATA")
end)

test("failures become readable toasts and leave state alone", function()
	toasts = {}
	local brief = replies.feedback_brief
	replies.feedback_brief = "fail"
	fb.apply({ "t1" }, "direct")
	flush()
	ok(string.find(toasts[#toasts], "Failed to send feedback to the agent", 1, true))
	eq(fb.busy:peek(), false)
	replies.feedback_brief = brief
end)

test("an undo or redo (any `changed` of this Design) reloads the revisions right away", function()
	list()
	local function loads(): number
		local n = 0
		for _, c in calls do
			if c.name == "feedback_state" then
				n += 1
			end
		end
		return n
	end
	local before = loads()
	fire("changed", { did = "other" })
	eq(loads(), before, "another Design's change is ignored")
	fire("changed", { did = "D1", by = "undo" })
	eq(loads(), before + 1)
	fire("comments", { did = "D1" })
	eq(loads(), before + 2)
end)

test("author labels: a chat title only when it names the chat", function()
	local titles = { c1 = "Checkout fixes", c2 = "Agent", c3 = "  ", c4 = "c4" }
	local function title(id)
		return titles[id]
	end
	eq(Panel.who({ author = "Agent", chat = "c1" }, title), "Agent · Checkout fixes")
	eq(Panel.who({ author = "Agent", chat = "c2" }, title), "Agent", "no Agent · Agent")
	eq(Panel.who({ author = "Agent", chat = "c3" }, title), "Agent", "blank title")
	eq(Panel.who({ author = "Agent", chat = "c4" }, title), "Agent", "an id is no title")
	eq(Panel.who({ author = "Agent", chat = "zz" }, title), "Agent", "unknown chat")
	eq(Panel.who({ author = "Ana (guest, unverified)" }, title), "Ana (guest, unverified)", "guests as written")
	eq(Panel.who({ author = "" }, title), "You")
end)

test("visibility: an internal thread says so on its row; the card toggles it through the service", function()
	replies.feedback_state.threads[1].internal = true
	fb.load()
	flush()
	local n = list()
	ok(has_text(n, "Internal"), "row chip")
	local co = { L = L, prefix = "board-comment" }
	local card = fb.thread_extra(co, threads[1])
	click(card, "board-comment-visibility")
	local v = last("comment_visibility")
	eq(v.id, threads[1].id)
	eq(v.internal, false, "internal to shared")
	replies.feedback_state.threads[1].internal = nil
	fb.load()
	flush()
	card = fb.thread_extra(co, threads[1])
	click(card, "board-comment-visibility")
	eq(last("comment_visibility").internal, true, "shared to internal")
end)

test("standalone board: the brief goes into the board's agent field, not a chat", function()
	invoked = {}
	toasts = {}
	local keep = pin_tool.session
	pin_tool.session = function()
		return nil
	end
	ui.state("lab.draft.D1", ""):set("")
	ok(fb.board_draft == ui.state("lab.draft.D1", ""), "the board's own field state, taken while building")
	fb.apply({ "t1" }, "direct")
	flush()
	eq(ui.state("lab.draft.D1", ""):peek(), "BRIEF direct", "in the board's field")
	for _, i in invoked do
		ok(i.name ~= "zeron.compose.insert", "no chat composer")
	end
	ok(table.find(toasts, "Brief ready below"), "says where it went")
	-- a second brief goes under what's there
	fb.apply({ "t2" }, "copies")
	flush()
	pin_tool.session = keep
	eq(ui.state("lab.draft.D1", ""):peek(), "BRIEF direct\n\nBRIEF copies", "kept and added to")
	ok(table.find(toasts, "Brief ready below, copies made"), "copies toast")
end)

test("mirrored pins: on the copy of their layer, else the same point on the copy Screen; only threads sent with it", function()
	local ix = { by = {
		home = { bounds = { 0, 0, 390, 844 } }, home2 = { bounds = { 500, 0, 390, 844 } },
		title = { bounds = { 20, 40, 100, 30 } }, title2 = { bounds = { 540, 60, 100, 30 } },
	} }
	local r = { rid = "r1", screen = "home", copy = "home2", nodes = { title = "title2" }, threads = { "t1" } }
	local x, y = Panel.mirror_point(r, { node = "title", nx = 5, ny = 6, x = 25, y = 46 }, ix)
	eq(x, 545, "layer x")
	eq(y, 66, "layer y (the layer moved in the copy)")
	x, y = Panel.mirror_point(r, { node = "gone", nx = 5, ny = 6, x = 25, y = 46 }, ix)
	eq(x, 525, "screen x")
	eq(y, 46, "screen y")
	ok(Panel.in_revision(r, "t1"), "sent thread")
	ok(not Panel.in_revision(r, "t2"), "other thread")
	ok(Panel.in_revision({ threads = {} }, "t2"), "no list: all")
end)

test("palette, context menu and inspector rows", function()
	local acts = {}
	local ctx = {
		source = source, L = L, Kit = Kit, Look = { UI = "Inter" },
		selection = function()
			return { "title" }
		end,
		api = function()
			return nil
		end,
	}
	Ext.actions(ctx, function(a)
		table.insert(acts, a)
	end)
	local labels = {}
	for _, a in acts do
		labels[a.label] = a
		eq(a.section, "Review")
	end
	ok(labels["Apply open comments with AI"] and labels["Resolve all comments"] and labels["Accept all changes from Home revision"])
	eq(labels["Apply open comments with AI"].why(), nil)
	labels["Apply open comments with AI on copies"].run()
	flush()
	eq(last("feedback_brief").mode, "copies")
	labels["Apply comments on selection with AI"].run()
	flush()
	eq(last("feedback_brief").ids[1], "t1")
	local rows = {}
	Ext.context_menu(ctx, { "title" }, function(label, _k, fn)
		table.insert(rows, { label = label, fn = fn })
	end, function() end)
	eq(rows[1].label, "Apply comment with AI")
	local sec = Ext.inspector(ctx, { "home2" })
	ok(sec and sec.title == "Feedback revision")
	click(sec, "feedback-inspector-accept")
	eq(last("feedback_accept").rid, "r1")
	local sec2 = Ext.inspector(ctx, { "title" })
	ok(sec2 and sec2.title == "Comments")
	eq(Ext.inspector(ctx, { "nothing" }), nil)
end)

print(`\n{passed} passed, {failed} failed`)
if failed > 0 then
	error("thread_panel_test failed")
end
