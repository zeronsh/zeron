"""Lane 05 Selection (parity 023-032), applied by parity/loader.py.

Overlay modules (copied before this runs):
  engine/p05_arrange.luau     scale, replace, replace_inside, ungroup, order,
                              flip, rotate90 ops; root.page kept by root-level
                              wrap/unwrap/reparent/paste/insert/duplicate
  tab/p05_select.luau         deep box select, select parent/children/all,
                              arrange keys (pure)
  tab/p05_scale.luau          Scale tool state and its inspector section
  tab/ext/p05_selection.luau  palette rows, context rows, inspector (CONTRACT-01 §3)

This module wires what the extension points cannot reach: the op table in
engine/ops.luau, the Canvas's keys, Ctrl+drag, marquee and handle drags,
Duplicate's selection (Ctrl+D, Alt-drag, the palette: the copies, as the reference editor;
service_source counts the selection's writes so a late answer can tell),
and four buggy built-in rows of the shell (Paste to replace pasted into a frame
and deleted it, Flip only ever set true, front/back reversed a
multi-selection's order, Paste ignored the current page).
"""
import parity_lib

REQUIRED_FILES = ("engine/p05_arrange.luau", "tab/p05_select.luau", "tab/p05_scale.luau", "tab/p05_tree.luau",
                  "tab/ext/p05_selection.luau")
MARK = 'require("./p05_arrange")'

OPS = [("M.NAMES = {}", 'require("./p05_arrange").install(RUN, { renew = renew, M = M })\n\nM.NAMES = {}')]

CANVAS_HELPERS = '''	local tab_id = props.id or "design"
	-- (lane 05) the current page's roots only (lane 02's page_source)
	local function p05_root_ok(id: string): boolean
		local ps = (source :: any).page_source
		if ps and ps.on_page then
			return ps.on_page(id)
		end
		return true
	end
	local function p05_page(): string?
		local p = (source :: any).page
		return if type(p) == "table" and p.peek then p:peek() else nil
	end
	-- (lane 05) answers that arrive after the tab closed change nothing here
	local p05_alive = true
	ui.on_cleanup(function()
		p05_alive = false
	end)
'''

CANVAS_KEY_FN = '''	-- (lane 05) the format's arrange and selection keys (tab/p05_select.luau)
	local function p05_key(k: any): boolean
		local a = P05.action(k, {
			sel = sel,
			ix = function(): any
				return ix:peek()
			end,
			root_ok = p05_root_ok,
			scaling = P05Scale.on,
			tree = function(): any
				local t = (source :: any).tree
				return if type(t) == "table" and t.peek then t:peek() else nil
			end,
		})
		if not a then
			return false
		end
		if a.select then
			select(a.select)
			return true
		end
		if a.run == "scale" then
			if P05Scale.on() then
				P05Scale.stop()
			else
				P05Scale.start()
			end
			return true
		end
		if a.run == "scale_done" then
			P05Scale.stop()
			return true
		end
		if a.ops then
			send(a.ops, a.label, {
				done = function(ok: boolean, res: any)
					if ok and a.select_made and type(res) == "table" and type(res.ids) == "table" and #res.ids > 0 then
						local ids = {}
						for _, id in res.ids do
							if type(id) == "string" then
								table.insert(ids, id)
							end
						end
						selection:set(ids)
						if source.select then
							source.select(ids)
						end
					end
					if ok then
						P05Scale.say_warnings(res, a.label)
					end
				end,
			})
			return true
		end
		return false
	end

'''

CANVAS_DUPLICATE = '''		source.edit(ops, label, o)
	end
	-- (lane 05) Duplicate selects the new copies (tab/p05_select.luau)
	local function p05_duplicate(ops: { any }, label: string)
		P05.duplicate({
			ops = ops,
			label = label,
			send = send,
			get = sel,
			state = selection,
			set = function(ids: { string })
				selection:set(ids)
				if source.select then
					source.select(ids)
				end
			end,
			alive = function(): boolean
				return p05_alive
			end,
		})
	end
'''

CANVAS = [
    ('local Spacing = require("./spacing") -- (N7) gap/padding handles',
     'local Spacing = require("./spacing") -- (N7) gap/padding handles\n'
     'local P05 = require("./p05_select") -- (lane 05) selection rules and arrange keys\n'
     'local P05Scale = require("./p05_scale") -- (lane 05) the Scale tool'),
    ('\tlocal tab_id = props.id or "design"\n', CANVAS_HELPERS),
    ('\t\tsource.edit(ops, label, o)\n\tend\n', CANVAS_DUPLICATE),
    # Duplicate: Ctrl+D and the Alt-drag's drop select the copies, not the originals
    ('send({ { op = "duplicate", ids = Model.topmost(i, s) } }, "Duplicate")',
     'p05_duplicate({ { op = "duplicate", ids = Model.topmost(i, s) } }, "Duplicate")'),
    ('\t\t\thold_shown(sh0)\n\t\t\tsend(ops, label)\n',
     '\t\t\thold_shown(sh0)\n\t\t\tif d.dup then\n\t\t\t\tp05_duplicate(ops, label)\n\t\t\telse\n\t\t\t\tsend(ops, label)\n\t\t\tend\n'),
    # Shift on a selected layer keeps the selection, so a drag moves it with
    # the axis lock from the press; a release without a drag takes it out
    # (the file format defers the toggle with selectNodeOnMouseUp)
    ('\t\tif on_sel and not d.shift then\n\t\t\td.kind, d.id, d.click = "press", id, id\n\t\t\treturn\n\t\tend\n',
     '''		if on_sel and not d.shift then
			d.kind, d.id, d.click = "press", id, id
			return
		end
		if on_sel and d.shift and id and not is_label and has(s, id) then
			d.kind, d.id, d.click = "press", id, nil
			d.p05_toggle = id
			return
		end
'''),
    # (the toggle read into a local first: a branch on d.p05_toggle in the
    # chain would add a refinement of `d` to every branch after it)
    ('\t\tif d.kind == "press" and not d.moved and d.click and not d.shift then\n',
     '''		local p05_toggle = if d.kind == "press" and not d.moved then d.p05_toggle else nil
		if p05_toggle then
			local out = {}
			for _, o in sel() do
				if o ~= p05_toggle then
					table.insert(out, o)
				end
			end
			select(out)
		elseif d.kind == "press" and not d.moved and d.click and not d.shift then
'''),
    ('\tlocal function on_key(k: any): boolean?\n', CANVAS_KEY_FN + '\tlocal function on_key(k: any): boolean?\n'),
    ('\t\tif await_key(k) then\n\t\t\treturn true\n\t\tend\n\t\tlocal key = k.key\n',
     '\t\tif await_key(k) then\n\t\t\treturn true\n\t\tend\n'
     '\t\tif p05_key(k) then\n\t\t\treturn true\n\t\tend\n'
     '\t\tlocal key = k.key\n'),
    # Ctrl+drag: the format's deep box select from anywhere; Ctrl+click deep selects on release
    ('\t\tlocal id = Model.hit(ix:peek(), cx, cy, sel(), d.deep, nil)\n\t\tpress_on(id, d, false)',
     '''		if d.deep then
			d.kind = "marquee"
			d.deep_box = true
			d.scope = ""
			d.screen = nil
			d.start = if d.shift then table.clone(sel()) else {}
			d.p05_hit = P05.on_page(ix:peek(), Model.hit(ix:peek(), cx, cy, sel(), true, nil), p05_root_ok)
			return
		end
		local id = Model.hit(ix:peek(), cx, cy, sel(), d.deep, nil)
		press_on(id, d, false)'''),
    (('\t\tif e.ctrl or e.cmd then\n\t\t\tfor _, id in i.order do', '\t\telse\n\t\t\tlocal scope = d.scope'),
     '\t\tif e.ctrl or e.cmd or d.deep_box then\n\t\t\tfound = P05.box(i, r, true, p05_root_ok)\n'),
    ('for _, id in i.kids[scope] or {} do\n\t\t\t\tlocal n = i.by[id]\n\t\t\t\tif not n.it.lock and Model.meets(n.bounds, r) then',
     'for _, id in i.kids[scope] or {} do\n\t\t\t\tlocal n = i.by[id]\n'
     '\t\t\t\tif not n.it.lock and Model.meets(n.bounds, r) and (scope ~= "" or p05_root_ok(id)) then'),
    ('\t\telseif d.kind == "marquee" and not d.moved and not d.shift then',
     '\t\telseif d.deep_box and not d.moved then\n'
     '\t\t\tselect(P05.click(d.start, d.p05_hit, d.shift))\n'
     '\t\telseif d.kind == "marquee" and not d.moved and not d.shift then'),
    # Scale tool: handles keep the ratio and send one recursive scale
    ('local from_centre, keep = e.alt, e.shift', 'local from_centre, keep = e.alt, e.shift or P05Scale.on()'),
    ('\t\td.results = results\n',
     '\t\td.results = results\n\t\td.p05_k = (x1 - x0) / math.max(w, 1)\n\t\td.p05_centre = from_centre\n'),
    ('\t\telseif d.kind == "resize" and d.moved and d.results then',
     '''		elseif d.kind == "resize" and d.moved and d.results and d.p05_k and P05Scale.on() then
			local k = d.p05_k
			if math.abs(k - 1) < 1e-4 then
				clear_live()
				drop_lifted()
				return
			end
			local ids = d.ids
			local anchor = if d.p05_centre then { 0.5, 0.5 } else { 1 - d.hx, 1 - d.hy }
			hold_shown(sh0)
			send({ { op = "scale", ids = ids, factor = k, anchor = anchor, at = d.p05_at } }, "Scale", {
				done = function(ok: boolean, res: any)
					if ok then
						P05Scale.dragged(ids, k)
						P05Scale.say_warnings(res)
					end
				end,
			})
		elseif d.kind == "resize" and d.moved and d.results then'''),
    # Scale tool: the lifted layers drawn scaled about the fixed point, contents and all
    ("""				lifted:set_key({ k, "live" }, { maps = { [item.id] = r.map }, boxes = { [item.id] = { w = r.w, h = r.h } } })
			end
		end
""", """				lifted:set_key({ k, "live" }, { maps = { [item.id] = r.map }, boxes = { [item.id] = { w = r.w, h = r.h } } })
			end
		end
		-- (lane 05) Scale: drawn scaled about the fixed point, type, strokes and radii too
		if P05Scale.on() and d.p05_k then
			local axl = if from_centre or d.hx == 0.5 then w / 2 elseif d.hx == 0 then w else 0
			local ayl = if from_centre or d.hy == 0.5 then h / 2 elseif d.hy == 0 then h else 0
			local ax, ay = Draw.apply(f.m, axl, ayl)
			local sk = d.p05_k
			d.p05_at = { ax, ay }
			local sm = { a = sk, b = 0, c = 0, d = sk, e = ax * (1 - sk), f = ay * (1 - sk) }
			for li, item in lifted:peek() do
				lifted:set_key({ li, "live" }, { maps = { [item.id] = sm } })
			end
		end
"""),
    # Page-aware hit testing: the index knows which roots are on this page (Model.stack_at)
    ("\t\t\tix_cur = ix_kept.ix\n", "\t\t\tix_cur = ix_kept.ix\n\t\t\t;(ix_cur :: any).root_ok = p05_root_ok\n"),
    ('\t\t\tif n and n.it.t == "frame" then\n\t\t\t\tlocal r = screen_rect(n)',
     '\t\t\tif n and n.it.t == "frame" and p05_root_ok(n.id) then\n\t\t\t\tlocal r = screen_rect(n)'),
]

# Hit tests skip other pages' roots when the Canvas's index says which are on it.
# The Design's selection where it is made: every write counted, so a late
# Duplicate answer can tell whether it still owns the selection (any tab)
SOURCE = [
    ('\tlocal selection = ui.state(`design.{did}.selection`, {} :: { string })\n',
     '\t-- (lane 05) every write counted (p05_select `tracked`): a late Duplicate answer tells\n'
     '\tlocal selection = require("./p05_select").tracked(ui.state(`design.{did}.selection`, {} :: { string }), '
     '`design.{did}.selection`)\n'),
]

MODEL = [
    ("\t\t\tif n and not n.it.lock and M.inside(n, x, y) then",
     "\t\t\tlocal ok_root = parent ~= \"\" or (ix :: any).root_ok == nil or (ix :: any).root_ok(id)\n"
     "\t\t\tif n and not n.it.lock and ok_root and M.inside(n, x, y) then"),
]

# A hidden root draws nothing, and the Canvas kept its last drawing (the scene
# sent no entry for it, `order` still holds it) until a reload: a Canvas scene
# answers it empty. Show sends its drawing again.
SERVICE = [
    ("\treturn { did = d.did, version = d.version, theme = theme, overview = overview, roots = out,",
     """	-- (lane 05) a hidden root asked for goes back empty: the Canvas drops its drawing
	if args.node == nil and args.size == nil and args.state == nil and args.variants == nil then
		local sent = {}
		for _, e in out do
			sent[e.id] = true
		end
		for _, id in more do
			sent[id] = true
		end
		-- (`ids`: the roots this answer covers; lane 02 keeps them to one page)
		local hidden = {}
		for _, n in d.doc.children do
			if n.enabled == false then
				hidden[n.id] = true
			end
		end
		for _, id in ids do
			if hidden[id] and not sent[id] then
				sent[id] = true
				table.insert(out, { id = id, v = d.rootv[id] or 0, nodes = {} })
			end
		end
	end
	return { did = d.did, version = d.version, theme = theme, overview = overview, roots = out,"""),
    # A hidden layer had no box: the inspector indexed it and the plugin was
    # withdrawn when the tree selected one. It gets the box it would be drawn in.
    ("\tfor _, x in roots do\n\t\twalk(x)\n\tend\n",
     """	for _, x in roots do
		walk(x)
	end
	if box == nil then
		-- (lane 05) a hidden layer (or one inside it): where it would be drawn
		local f = draft:find(string.match(id, "^([^/]+)") or id)
		while f and f.parent do
			f = draft:find(f.parent.id)
		end
		if f then
			local rk = Resolve.new(d.doc, d.view_theme)
			rk.keep_disabled = true
			local kept = rk:roots(d.doc, { f.node.id })
			Layout.run(kept)
			for _, x in kept do
				walk(x)
			end
		end
	end
"""),
]

# The Layers tree (031): the format's click, range and toggle, multi-layer drags into
# one `layers_move`, the eye and the lock for the selection, inherited locks.
LAYERS = [
    ('local Look = require("./look")\n',
     'local Look = require("./look")\nlocal P05Tree = require("./p05_tree") -- (lane 05) the file format\'s tree rules\nlocal P05Toast = require("./toast")\n'),
    ("\tlocal function row(r: any, _i: number): Node\n",
     """	-- (lane 05) the tree's selection and edits; a refused edit says why
	local function p05_select(s: { string })
		selection:set(s)
		if source.select then
			source.select(s)
		end
	end
	local function p05_edit(ops: { any }, label: string)
		source.edit(ops, label, {
			done = function(ok: boolean, err: any)
				if not ok then
					local why = string.gsub(tostring(err), "^.-:%d+: ", "")
					P05Toast.show({ title = label, body = why, tone = "danger" })
				end
			end,
		})
	end

	local function row(r: any, _i: number): Node
"""),
    ("if last_click.id == n.id and now - last_click.at < 500 and not (e.shift or e.cmd) then",
     "if last_click.id == n.id and now - last_click.at < 500 and not (e.shift or e.cmd or e.ctrl) then"),
    ("\t\t\t\tselect(n.id, e.shift or e.cmd)\n",
     "\t\t\t\tp05_select(P05Tree.click(selection:peek() or {}, rows:peek(), n.id, e))\n"),
    ("""			on_drag = function(): any
				return { layer = n.id }
			end,
			drop_when = function(p: any): boolean
				return type(p) == "table" and p.layer ~= nil and p.layer ~= n.id
			end,""",
     """			on_drag = function(): any
				local ids = P05Tree.dragged(selection:peek() or {}, rows:peek(), source.tree:peek(), n.id)
				if not is_sel() then
					p05_select({ n.id })
				end
				return { layer = n.id, layers = ids }
			end,
			drop_when = function(p: any): boolean
				return P05Tree.can_drop(p, n, source.tree:peek())
			end,"""),
    (("\t\t\t\tlocal where = if e.local_y < 8 then", "\t\t\t\tlocal d = drop:peek()\n"),
     "\t\t\t\tlocal where = P05Tree.where(n, e.local_y, ROW_H)\n"),
    (("\t\t\t\tlocal list = source.tree:peek()\n\t\t\t\tlocal kids = kids_of(list)\n", "\t\t\t-- the drop line: 2px accent"),
     "\t\t\t\tp05_edit(P05Tree.drop_op(p, n.id, d.where))\n\t\t\tend,\n"),
    ("""					pinned = n.lock == true,
					on_click = function()
						set(n.id, { locked = if n.lock then "__null" else true }, if n.lock then "Unlock" else "Lock")
					end,""",
     """					pinned = n.lock == true or P05Tree.locked_above(source.tree:peek(), n),
					on_click = function()
						p05_edit(P05Tree.toggle_ops(selection:peek() or {}, rows:peek(), source.tree:peek(), n, "lock"))
					end,"""),
    ("""					on_click = function()
						set(n.id, { enabled = if n.hidden then "__null" else false }, if n.hidden then "Show" else "Hide")
					end,""",
     """					on_click = function()
						p05_edit(P05Tree.toggle_ops(selection:peek() or {}, rows:peek(), source.tree:peek(), n, "hidden"))
					end,"""),
    ("{r.n.lock}:{r.depth}", "{r.n.lock}:{P05Tree.locked_above(source.tree:peek(), r.n)}:{r.depth}"),
]

# Built-in rows that misbehave; optional (a lower lane may own the anchor).
CANVAS_OPTIONAL = [
    ('send({ { op = "paste", into = if #s == 1 then s[1] else nil } }, "Paste")',
     'send({ { op = "paste", into = if #s == 1 then s[1] else nil, page = p05_page() } }, "Paste")'),
]

SHELL_PAGE = 'page = if type((source :: any).page) == "table" then (source :: any).page:peek() else nil'

SHELL_OPTIONAL = [
    # Duplicate in the palette selects the copies (as Ctrl+D); none applied after the tab closed
    ('\tlocal function has_sel(): string?\n',
     '\t-- (lane 05) answers that arrive after the tab closed change nothing here\n'
     '\tlocal p05_open = true\n\tui.on_cleanup(function()\n\t\tp05_open = false\n\tend)\n'
     '\tlocal function has_sel(): string?\n'),
    ('edit({ { op = "duplicate", ids = sel_ids() } }, "Duplicate")',
     'require("./p05_select").duplicate({ ops = { { op = "duplicate", '
     # a layer inside another selected one goes with it, as Ctrl+D (Model.topmost)
     'ids = if api and api.index then require("./model").topmost(api.index:peek(), sel_ids()) else sel_ids() } }, '
     'label = "Duplicate", send = source.edit, get = sel_ids, state = source.selection, set = function(ids: { string })\n'
     # (the shell's source is `any`: the select it may have, typed, so the
     # analyzer sees a function behind the check)
     '\t\t\t\t\tsource.selection:set(ids)\n'
     '\t\t\t\t\tlocal pick: ((ids: { string }) -> ())? = source.select\n'
     '\t\t\t\t\tif pick then\n\t\t\t\t\t\tpick(ids)\n\t\t\t\t\tend\n'
     '\t\t\t\tend, alive = function(): boolean\n\t\t\t\t\treturn p05_open\n\t\t\t\tend })'),
    ('edit({ { op = "paste", into = ids[1] }, { op = "delete", ids = ids } }, "Paste to replace")',
     'edit({ { op = "replace", ids = ids } }, "Paste to replace")'),
    ('edit({ { op = "paste", into = into } }, "Paste")',
     'edit({ { op = "paste", into = into, ' + SHELL_PAGE + ' } }, "Paste")'),
    ('edit({ { op = "paste", into = if #ids == 1 then ids[1] else nil } }, "Paste")',
     'edit({ { op = "paste", into = if #ids == 1 then ids[1] else nil, ' + SHELL_PAGE + ' } }, "Paste")'),
    ('\t\t\t\teach(function(id)\n\t\t\t\t\treturn { op = "update", id = id, props = { flipX = true } }\n\t\t\t\tend, "Flip")',
     '\t\t\t\tedit({ { op = "flip", ids = ids, axis = "x" } }, "Flip")'),
    ('\t\t\t\teach(function(id)\n\t\t\t\t\treturn { op = "update", id = id, props = { flipY = true } }\n\t\t\t\tend, "Flip")',
     '\t\t\t\tedit({ { op = "flip", ids = ids, axis = "y" } }, "Flip")'),
    ('\t\t\t\teach(function(id)\n\t\t\t\t\treturn { op = "reorder", id = id, to = "front" }\n\t\t\t\tend, "Bring to front")',
     '\t\t\t\tedit({ { op = "order", ids = ids, to = "front" } }, "Bring to front")'),
    ('\t\t\t\teach(function(id)\n\t\t\t\t\treturn { op = "reorder", id = id, to = "back" }\n\t\t\t\tend, "Send to back")',
     '\t\t\t\tedit({ { op = "order", ids = ids, to = "back" } }, "Send to back")'),
    ('for _, id in sel_ids() do\n\t\t\t\t\ttable.insert(ops, { op = "reorder", id = id, to = "front" })\n\t\t\t\tend',
     'table.insert(ops, { op = "order", ids = sel_ids(), to = "front" })'),
    ('for _, id in sel_ids() do\n\t\t\t\t\ttable.insert(ops, { op = "reorder", id = id, to = "back" })\n\t\t\t\tend',
     'table.insert(ops, { op = "order", ids = sel_ids(), to = "back" })'),
    # The shortcuts sheet: what lane 05 binds
    ('{ title = "Order", rows = { { label = "Bring to front", keys = { "]" } }, { label = "Send to back", keys = { "[" } } } },',
     '{ title = "Order", rows = { { label = "Bring to front", keys = { "]" } }, { label = "Send to back", keys = { "[" } }, '
     '{ label = "Bring forward", keys = { "Ctrl", "]" } }, { label = "Send backward", keys = { "Ctrl", "[" } } } },'),
    ('{ label = "Add flex layout", keys = { "⇧", "A" } } } },',
     '{ label = "Add flex layout", keys = { "⇧", "A" } }, { label = "Ungroup", keys = { "Ctrl", "⇧", "G" } } } },'),
    ('{ label = "Deep select", keys = { "Ctrl", "Click" } } } },',
     '{ label = "Deep select", keys = { "Ctrl", "Click" } }, { label = "Deep box select", keys = { "Ctrl", "Drag" } }, '
     '{ label = "Select parent", keys = { "⇧", "Enter" } } } },'),
    ('{ label = "Hand", keys = { "H" } }, { label = "Pan", keys = { "Space" } } } },',
     '{ label = "Hand", keys = { "H" } }, { label = "Pan", keys = { "Space" } }, { label = "Scale", keys = { "K" } } } },'),
]

skipped = []


def _optional(root, patch, path, pairs):
    text = (root / (path + ".luau")).read_text()
    take = []
    for before, after in pairs:
        if text.count(before) == 1:
            take.append((before, after))
        else:
            skipped.append(f"{path}: {before[:60]!r}")
    if take:
        patch(root, path, take)


def apply(root, patch):
    if parity_lib.has(root, "engine/ops.luau", MARK):
        return  # already applied to this copy
    for need in REQUIRED_FILES:
        if not (root / need).is_file():
            raise FileNotFoundError(f"{need} missing: the overlay was not copied")
    skipped.clear()
    patch(root, "engine/ops", OPS)
    patch(root, "tab/canvas", CANVAS)
    patch(root, "tab/model", MODEL)
    patch(root, "tab/layers", LAYERS)
    patch(root, "tab/service_source", SOURCE)
    patch(root, "service", SERVICE)
    _optional(root, patch, "tab/canvas", CANVAS_OPTIONAL)
    _optional(root, patch, "tab/shell", SHELL_OPTIONAL)
    for s in skipped:
        print("p05: left a built-in row as it was (anchor changed):", s)
