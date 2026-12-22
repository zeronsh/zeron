"""Lane 06 Editor controls (audit 002, 017, 036-039, 053, 054). Contract: reports/06.md.

Palette rows, keys, context rows and the Note/Metadata inspector sections
come in through lane 01's hub (overlay/tab/ext/p06_editor_controls.luau;
the sections in its top slot, before Props on the Design tab).
This module only wires what the hub cannot reach:

  tab/kit       number fields evaluate full expressions (tab/p06_calc), scrub
                with Shift x10 / Alt x0.1, Up/Down step, refused input explains
  tab/props     variable-bound and mixed number fields use the same arithmetic
  tab/proto_panel  its number popover fields too
  tab/shell     the title keeps its width (cut past 240).
                Hide UI: one focus state gates the panels and hides every
                island; a "Show UI" pill; the keyboard reference indexes every
                palette action with keys
  tab/canvas    the sticky note tool (N): a click places the format's 250x219 note,
                a drag sizes it, typing starts in it
  engine/edit   `note` and `metadata` are known node keys (no warnings)
  engine/design_file    the file format notes import as notes and Lab notes export as the reference editor notes;
                metadata edits reach a re-exported the file format placeholder
  service       gallery rows carry created, kind and file name; tree rows
                say which layers are sticky notes
  engine/library  library copies are marked as such
  gallery       All / Drafts / Files / Shared / Library, Created sort, grid or list;
                a Learn tab (audit 017, tab/p06_learn_view) and "Learn the basics"
                in an empty gallery; the editor's Help sheet shows the same lessons
  manifest      the clipboard permission (eyedropper and Copy source link)

Every replacement keeps its anchor text so later lanes still match.
"""
import parity_lib

KIT = [
    # full expressions, a reason when refused
    (("\t\t\t-- (Arithmetic, as pen's fields take it: \"120+8\".)", "\t\tscrub = if o.read_only then nil else function(d: number)"),
     """\t\t\t-- (Arithmetic, as the format's fields take it: "120+8".)
\t\t\t-- (lane 06) any expression: "(1440 - 2*24) / 3", "*2", "-=8", "50%"
\t\t\tlocal n, why = require("./p06_calc").eval(t, o.get())
\t\t\tif n then
\t\t\t\to.set(clamp(n))
\t\t\telseif why and string.find(t, "%S") then
\t\t\t\trequire("./p06_calc").refused(t, why)
\t\t\tend
\t\tend,
"""),
    # Shift scrubs ten at a time, Alt a tenth
    ("\t\t\t\t\tif d ~= scrubbed then\n\t\t\t\t\t\to.scrub(d - scrubbed)",
     "\t\t\t\t\tif d ~= scrubbed then\n\t\t\t\t\t\tlocal _p06_step = if e.shift then 10 elseif e.alt then 0.1 else 1\n"
     "\t\t\t\t\t\to.scrub((d - scrubbed) * _p06_step)"),
    # Up / Down step a focused number field (Shift: by ten)
    ("\t\tselect_on_focus = true,\n\t\ton_focus = function()\n\t\t\tfocused:set(true)\n\t\tend,",
     "\t\tselect_on_focus = true,\n"
     "\t\ton_key = if o.scrub and not o.read_only then function(k: any): boolean?\n"
     "\t\t\tif (k.key == \"ArrowUp\" or k.key == \"ArrowDown\") and not (k.cmd or k.alt) then\n"
     "\t\t\t\tlocal step = (if k.key == \"ArrowUp\" then 1 else -1) * (if k.shift then 10 else 1)\n"
     "\t\t\t\t-- (the value shown lags an edit by one reply: steps taken meanwhile add up)\n"
     "\t\t\t\tlocal shown, field = o.value(), o.id or o.label or \"\"\n"
     "\t\t\t\tlocal kit: any, scrub: any = M, o.scrub\n"
     "\t\t\t\tlocal a = kit._p06_arrow\n"
     "\t\t\t\tif not a or a.field ~= field or a.shown ~= shown then\n"
     "\t\t\t\t\ta = { field = field, shown = shown, acc = 0 }\n"
     "\t\t\t\t\tkit._p06_arrow = a\n"
     "\t\t\t\tend\n"
     "\t\t\t\ta.acc += step\n"
     "\t\t\t\tscrub(a.acc)\n"
     "\t\t\t\treturn true\n\t\t\tend\n\t\t\treturn nil\n\t\tend else nil,\n"
     "\t\ton_focus = function()\n\t\t\tfocused:set(true)\n\t\tend,"),
]

PROPS = [
    ("\t\t\t\tcommit = function(t: string)\n\t\t\t\t\tlocal x = tonumber(t)\n",
     "\t\t\t\tcommit = function(t: string)\n\t\t\t\t\tlocal x = tonumber(t) or require(\"./p06_calc\").number(t)\n"),
    ("\t\t\t\tcommit = function(t: string)\n\t\t\t\t\tlocal y = tonumber(t)\n",
     "\t\t\t\tcommit = function(t: string)\n\t\t\t\t\tlocal y = tonumber(t) or require(\"./p06_calc\").number(t)\n"),
]

PROTO = [
    ("\t\t\t\t\tcommit = function(text: string)\n\t\t\t\t\t\tlocal v = tonumber(text)\n",
     "\t\t\t\t\tcommit = function(text: string)\n\t\t\t\t\t\tlocal v = tonumber(text) or require(\"./p06_calc\").number(text)\n"),
]

SHELL = [
    # one focus state; panels seen through it (no pref is written while hidden)
    ("\tlocal left_open = auto_open(1100, \"left_open\")\n",
     "\tlocal left_open = auto_open(1100, \"left_open\")\n"
     "\t-- (lane 06) Hide UI: panels read through the focus state\n"
     "\tlocal P06 = require(\"./p06_controls\")\n"
     "\tlocal p06_focus = P06.focus(source, function(v: boolean): any\n"
     "\t\treturn ui.state(`design-lab.p06.focus.{props.id or \"tab\"}`, v)\n"
     "\tend)\n"
     "\tleft_open = P06.gate(left_open, p06_focus)\n"
     "\tprops_open = P06.gate(props_open, p06_focus)\n"),
    # the islands hide with it, and a pill brings them back
    ("\treturn ui.overlay {\n\t\tid = `design-editor-{props.id or \"design\"}`,",
     "\tlocal function p06_shown(node: Node): Node\n"
     "\t\treturn ui.show(function(): boolean\n\t\t\treturn not p06_focus:get()\n\t\tend, node)\n\tend\n"
     "\ttitle, sidebar, rail, topright, zoom = p06_shown(title), p06_shown(sidebar), p06_shown(rail), p06_shown(topright), p06_shown(zoom)\n"
     "\tlocal p06_timeline: any = Timeline\n"
     "\tlocal Timeline: any = setmetatable({ Panel = function(...): Node\n"
     "\t\treturn p06_shown(p06_timeline.Panel(...))\n\tend }, { __index = p06_timeline })\n"
     "\tlocal p06_pill = ui.show(function(): boolean\n\t\treturn p06_focus:get()\n\tend, ui.button {\n"
     "\t\tid = \"show-ui\",\n\t\tlabel = \"Show UI\",\n\t\ttooltip = \"Show UI  Ctrl \\\\\",\n"
     "\t\tabsolute = true,\n\t\tleft = Look.EDGE,\n\t\ttop = Look.EDGE,\n"
     "\t\th = 32,\n\t\tpx = 10,\n\t\tgap = 8,\n\t\trounded = 10,\n\t\titems = \"center\",\n"
     "\t\tbg = L.card,\n\t\tborder = 1,\n\t\tborder_color = L.rim,\n\t\tcolor = L.fg,\n\t\topacity = 0.85,\n"
     "\t\thover = { opacity = 1 },\n"
     "\t\ton_click = function()\n\t\t\tp06_focus:set(false)\n\t\t\tif api and api.focus then\n\t\t\t\tapi.focus()\n\t\t\tend\n\t\tend,\n"
     "\t\tKit.icon(\"eye\", 14),\n\t\tKit.text(L, \"Show UI\", { size = 12, weight = 500 }),\n"
     "\t\tKit.keycaps(L, { \"Ctrl\", \"\\\\\" }),\n\t})\n"
     "\treturn ui.overlay {\n\t\tid = `design-editor-{props.id or \"design\"}`,"),
    ("\t\tToast.Stack { L = L },\n\t}\nend\n\nreturn M",
     "\t\tp06_pill,\n\t\tToast.Stack { L = L },\n\t}\nend\n\nreturn M"),
    # (017) the canvas knows its editor's Learn sheet (for Escape), without lane 08
    ("\t\tCanvas {\n\t\t\tsource = source,\n",
     "\t\tCanvas {\n\t\t\tsource = source,\n\t\t\tp06_editor = ext_ctx, -- (lane 06, 017) whose Learn sheet a free Escape closes\n"),
    # (017) the Learn sheet (Command palette, Help, Learn Design Lab)
    ("\t\tp06_pill,\n\t\tToast.Stack { L = L },",
     "\t\tp06_pill,\n"
     "\t\trequire(\"./p06_learn_view\")(ui).sheet({\n"
     "\t\t\teditor = ext_ctx, -- (this editor's own sheet, even beside another on the same source)\n"
     "\t\t\tL = L,\n"
     "\t\t\tarea = function(): any\n\t\t\t\treturn { w = width:get(), h = pre.hgt:get() }\n\t\t\tend,\n"
     "\t\t\tbutton_focused = Pointer.button_focused,\n"
     # (focus read into a local: a guarded api.focus() reads to the analyzer
     # as a call of an error type, `api` being `any`)
     "\t\t\tfocus = function()\n\t\t\t\tlocal f = api and api.focus\n\t\t\t\tif f then\n\t\t\t\t\tf()\n\t\t\t\tend\n\t\t\tend,\n"
     "\t\t}),\n"
     "\t\tToast.Stack { L = L },"),
    # the keyboard reference lists every palette action that has keys
    # (after p01, which lists extension keys) plus the palette's own keyed commands
    ("local shortcuts = Palette.Shortcuts { L = L, open = shortcuts_open, groups = Ext.shortcuts(ext_ctx, SHORTCUTS), left = centred(600) }",
     "local p06_sheet = Ext.shortcuts(ext_ctx, SHORTCUTS)\n"
     "\tlocal p06_ok, p06_groups = pcall(function(): any\n\t\treturn P06.index(p06_sheet, palette_actions())\n\tend)\n"
     "\tlocal shortcuts = Palette.Shortcuts { L = L, open = shortcuts_open, groups = if p06_ok then p06_groups else p06_sheet, left = centred(600) }"),
]

SHELL += [
    # the title at its own width (it was squeezed to "D…" with room to spare), cut past 240
    ("\t\t\titems = \"center\",\n\t\t\tmin_w = 0,\n\t\t\tshrink = 1,\n\t\t\ton_click = function()\n\t\t\t\tif open_brief then\n",
     "\t\t\titems = \"center\",\n\t\t\tshrink = 0,\n\t\t\ton_click = function()\n\t\t\t\tif open_brief then\n"),
    ('\t\t\tui.text { source.name or "Design", text_size = 13, weight = 600, color = L.fg, font = Look.UI, truncate = true, min_w = 0, shrink = 1 },\n',
     '\t\t\tui.text { source.name or "Design", text_size = 13, weight = 600, color = L.fg, font = Look.UI, truncate = true, max_w = 240, shrink = 0 },\n'),
]

CANVAS = [
    ("\t\tlocal node = make_node(t, w, h)\n\t\tif t == \"text\" then\n",
     "\t\t-- (lane 06) the sticky note tool: the format's note, straight into its words\n"
     "\t\tif t == \"note\" then\n"
     "\t\t\tlocal P06 = require(\"./p06_controls\")\n"
     "\t\t\tlocal nx, ny, nw, nh = P06.note_place(d.moved == true and r ~= nil, x, y, w, h)\n"
     "\t\t\tinsert(P06.note_node(nw, nh), d.parent or \"\", round(nx), round(ny), \"Add sticky note\", function(ids: { string })\n"
     "\t\t\t\tlocal fid, tries = ids[1], 0\n"
     "\t\t\t\tlocal function go()\n"
     "\t\t\t\t\ttries += 1\n"
     "\t\t\t\t\tlocal kids = ix:peek().kids[fid]\n"
     "\t\t\t\t\tif kids and kids[1] then\n"
     "\t\t\t\t\t\tselect({ kids[1] })\n"
     "\t\t\t\t\t\tedit_when_in(kids[1])\n"
     "\t\t\t\t\telseif tries < 40 then\n"
     "\t\t\t\t\t\tui.after(25, go)\n"
     "\t\t\t\t\tend\n"
     "\t\t\t\tend\n"
     "\t\t\t\tgo()\n"
     "\t\t\tend)\n"
     "\t\t\treturn\n"
     "\t\tend\n"
     "\t\tlocal node = make_node(t, w, h)\n\t\tif t == \"text\" then\n"),
]

CANVAS += [
    # (017) Canvas's props declare the editor whose Learn sheet a free Escape
    # closes, with or without lane 08 (whose own `editor` goes before
    # on_preview: this sits before both, so either applies first)
    ("on_panel_tab: (() -> ())?, ", "on_panel_tab: (() -> ())?, p06_editor: any?, "),
    # Escape with the UI hidden and nothing selected is the editor's (it shows
    # the UI again): everything above (a pan, the file, a tool, interactions, a
    # comment pin) still comes first, and with a selection Escape still clears
    # it. Returning nothing hands the key to the editor overlay, whose
    # extension hook takes it, so it is handled once.
    ("\t\t-- (pen: Escape clears the selection; Shift+Enter is the parent.)\n\t\tif key == \"Escape\" then\n",
     "\t\t-- (lane 06) the UI hidden and nothing selected: the editor shows it again\n"
     "\t\tif key == \"Escape\" and #s == 0 and require(\"./p06_controls\").focus(props.source):peek() then\n"
     "\t\t\treturn nil\n"
     "\t\tend\n"
     "\t\t-- (lane 06, 017) this editor's Learn sheet open, nothing selected, no Play: the editor closes it\n"
     "\t\tif key == \"Escape\" and #s == 0 and not (props.playing ~= nil and props.playing:peek() ~= nil) then\n"
     "\t\t\tlocal p06_learn = require(\"./p06_learn\").sheet(props.p06_editor)\n"
     "\t\t\tif p06_learn and p06_learn.is_open() then\n"
     "\t\t\t\treturn nil\n"
     "\t\t\tend\n"
     "\t\tend\n"
     "\t\t-- (pen: Escape clears the selection; Shift+Enter is the parent.)\n\t\tif key == \"Escape\" then\n"),
    # (whether Play is on, for the editor's Escape: Play's own closes it)
    ("\t\t\tawait_key = function(k: any): boolean\n",
     "\t\t\tp06_playing = function(): boolean\n"
     "\t\t\t\treturn props.playing ~= nil and props.playing:peek() ~= nil\n"
     "\t\t\tend,\n"
     "\t\t\tawait_key = function(k: any): boolean\n"),
]

EDIT = [
    # (01 integration) the line's tail only: lane 02 adds page = true at its head
    ("lintIgnore = true, states = true, interactions = true, scroll = true, match = true }\n",
     "lintIgnore = true, states = true, interactions = true, scroll = true, match = true }\n"
     "-- (lane 06) a sticky note's mark and a layer's source details\n"
     "ALWAYS.note = true\nALWAYS.metadata = true\n"),
]

DESIGN_FILE = [
    # import: a file note is a note in the Lab
    ("\t\tout.fill = if type(n.color) == \"string\" then n.color else \"#FEE484\"\n",
     "\t\tout.fill = if type(n.color) == \"string\" then n.color else \"#FEE484\"\n\t\tout.note = true\n"),
    # export: a note made in the Lab is a file note
    ("\tif type(st.node) == \"table\" then\n\t\treturn self:unplace(vn, st)\n\tend\n",
     "\tif type(st.node) == \"table\" then\n\t\treturn self:unplace(vn, st)\n\tend\n"
     "\tif vn.type == \"frame\" and vn.note == true then\n\t\treturn self:note_out(vn)\n\tend\n"),
    ("-- A wrapper frame back to the reusable node it holds.\n",
     "-- (lane 06) A sticky note made in the Lab, as the format's note.\n"
     "function Exp:note_out(vn: any): any\n"
     "\tlocal out: any = { type = \"note\", id = self:design_file_id(vn.id) }\n"
     "\tfor _, k in { \"name\", \"x\", \"y\", \"width\", \"height\", \"enabled\", \"opacity\", \"rotation\", \"theme\", \"metadata\" } do\n"
     "\t\tif vn[k] ~= nil then\n\t\t\tout[k] = copy(vn[k])\n\t\tend\n\tend\n"
     "\tif vn.absolute == true then\n\t\tout.layoutPosition = \"absolute\"\n\tend\n"
     "\tlocal f = vn.fill\n"
     "\tif type(f) == \"table\" and f.type == \"color\" then\n\t\tf = f.color\n\tend\n"
     "\tif type(f) == \"string\" and string.upper(f) ~= \"#FEE484\" then\n\t\tout.color = f\n\tend\n"
     "\tlocal text = nil\n"
     "\tfor _, c in list(vn.children) do\n"
     "\t\tif type(c) == \"table\" and c.type == \"text\" and type(c.content) == \"string\" and (text == nil or c.name == \"content\") then\n"
     "\t\t\ttext = c.content\n\t\tend\n\tend\n"
     "\tif text ~= nil and text ~= \"\" then\n\t\tout.content = text\n\tend\n"
     "\treturn out\nend\n\n"
     "-- A wrapper frame back to the reusable node it holds.\n"),
    # a placeholder's metadata follows the Lab's edits (kept: metadata.vu)
    ("\t-- the text drawn for a note or a prompt, as edited\n",
     "\tdo -- (lane 06) metadata removed or changed in the Lab\n"
     "\t\tlocal was = p.metadata\n"
     "\t\tlocal now = vn.metadata\n"
     "\t\tif type(now) == \"table\" then\n\t\t\tp.metadata = copy(now)\n"
     "\t\telseif now == nil then\n\t\t\tp.metadata = nil\n\t\tend\n"
     "\t\tif type(was) == \"table\" and was.vu ~= nil and (type(p.metadata) ~= \"table\" or p.metadata.vu == nil) then\n"
     "\t\t\tp.metadata = if type(p.metadata) == \"table\" then p.metadata else { type = was.type }\n"
     "\t\t\tp.metadata.vu = copy(was.vu)\n\t\tend\n\tend\n"
     "\t-- the text drawn for a note or a prompt, as edited\n"),
]

SERVICE = [
    # tree rows say which layers are sticky notes (the note's context menu row)
    ("\t\t\t\t-- `txt`: a text's content (its first 200 bytes), for Find.\n",
     "\t\t\t\t-- (lane 06) `note`: a sticky note (every row says, so a missing mark is an older service)\n"
     "\t\t\t\titem.note = n.note == true\n"
     "\t\t\t\t-- `txt`: a text's content (its first 200 bytes), for Find.\n"),
    ("\t\ttable.insert(list, { did = r.did, name = r.name, updated = r.updated, opened = r.opened, version = r.version })\n",
     "\t\ttable.insert(list, { did = r.did, name = r.name, updated = r.updated, opened = r.opened, version = r.version })\n"
     "\t\trequire(\"./engine/p06_designs\").decorate(list[#list], r, Designs)\n"),
]

LIBRARY = [
    ("        local d = Designs.create(name, doc)\n        M.bind(d)\n",
     "        local d = Designs.create(name, doc)\n        M.bind(d)\n"
     "        require(\"./p06_designs\").mark(Designs, d.did, \"library\")\n"),
]

GALLERY = [
    # the kept choices
    ('\t\tlocal sort = ui.use_state(if ctx.prefs.get("gallery_sort") == "name" then "name" else "recent")\n',
     '\t\tlocal sort = ui.use_state(if ctx.prefs.get("gallery_sort") == "name" then "name" else "recent")\n'
     '\t\t-- (lane 06) drafts, files, shared and library copies; grid or list\n'
     '\t\tlocal P06G = require("./p06_gallery")\n'
     '\t\tif ctx.prefs.get("gallery_sort") == "created" then\n\t\t\tsort:set("created")\n\t\tend\n'
     '\t\tlocal kind = ui.use_state(P06G.pref(ctx.prefs, "gallery_kind", P06G.KINDS, "all"))\n'
     '\t\tlocal view = ui.use_state(P06G.pref(ctx.prefs, "gallery_view", P06G.VIEWS, "grid"))\n'),
    # filtered by kind, sorted by the choice
    ('\t\t\tif sort:get() == "name" then\n\t\t\t\ttable.sort(out, function(a: any, b: any): boolean\n',
     '\t\t\tout = P06G.filter(out, kind:get())\n\t\t\tP06G.sort(out, sort:get())\n'
     '\t\t\tif sort:get() == "name" then\n\t\t\t\ttable.sort(out, function(a: any, b: any): boolean\n'),
    ('\t\tlocal function cols(): number\n',
     '\t\tlocal counts = ui.computed(function(): any\n\t\t\treturn P06G.counts(all:get())\n\t\tend)\n'
     '\t\tlocal function cols(): number\n'),
    # list rows stack PER_ROW to a virtual row
    ('\t\t\tlocal list, k = shown:get(), cols()\n',
     '\t\t\tlocal list, k = shown:get(), cols()\n\t\t\tlocal p06_view = view:get()\n'
     '\t\t\tif p06_view == "list" then\n\t\t\t\tk = P06G.PER_ROW\n\t\t\tend\n'),
    ('\t\t\t\ttable.insert(out, { key = `{(i - 1) // k}`, items = items, k = k })\n',
     '\t\t\t\ttable.insert(out, { key = `{(i - 1) // k}`, items = items, k = k })\n\t\t\t\tout[#out].view = p06_view\n'),
    ('\t\t\t\tlocal parts = { tostring(r.k) }\n',
     '\t\t\t\tlocal parts = { tostring(r.k) }\n\t\t\t\ttable.insert(parts, tostring(r.view))\n'),
    ('\t\t\t\tlocal r = now:peek()\n\t\t\t\tlocal cards: { Node } = {}\n',
     '\t\t\t\tlocal r = now:peek()\n'
     '\t\t\t\tif r.view == "list" then\n'
     '\t\t\t\t\treturn P06G.list_block({ ctx = ctx, panel = panel, renaming = renaming, mini = p06_mini, ago = status.ago, since = status.since, FadeText = FadeText, ContextMenu = ContextMenu }, r.items, ROW_H)\n'
     '\t\t\t\tend\n'
     '\t\t\t\tlocal cards: { Node } = {}\n'),
    # the controls: Created sort, kind, view; wrapping on narrow panels
    ('options = { { value = "recent", label = "Recent" }, { value = "name", label = "Name" } },',
     'options = P06G.SORTS,'),
    ('\t\t\t\t\t\ton_change = function(v: any)\n\t\t\t\t\t\t\tctx.prefs.set("gallery_sort", v)\n\t\t\t\t\t\tend,\n\t\t\t\t\t},\n',
     '\t\t\t\t\t\ton_change = function(v: any)\n\t\t\t\t\t\t\tctx.prefs.set("gallery_sort", v)\n\t\t\t\t\t\tend,\n\t\t\t\t\t},\n'
     '\t\t\t\t\ttable.unpack(P06G.controls(Tabs, kind, view, ctx.prefs, counts)),\n'),
    ('w_full = true, gap = "$space.3", items = "center",\n',
     'w_full = true, gap = "$space.3", items = "center",\n                    flex_wrap = true,\n'),
    # a filter that leaves nothing says so
    ('\t\t\t\t\t\t\t\treturn `No designs match “{query:get()}”`\n',
     '\t\t\t\t\t\t\t\treturn P06G.nomatch(query:get(), kind:get())\n'),
    ('\t\t\t\t\t\t\tbody = "Try another name.",\n',
     '\t\t\t\t\t\t\tbody = function(): string\n\t\t\t\t\t\t\t\treturn if kind:get() ~= "all" and query:get() == "" then "Choose All to see every design." else "Try another name."\n\t\t\t\t\t\t\tend,\n'),
    # a list row's picture, from the cards' thumbnail cache
    ('\tlocal function Card(d: any, props: any): Node\n',
     '\tlocal function p06_mini(d: any): Node\n'
     '\t\tui.after(0, function()\n\t\t\twant(d.did, tonumber(d.version))\n\t\tend)\n'
     '\t\treturn ui.div {\n\t\t\tw = 56,\n\t\t\th = 36,\n\t\t\tshrink = 0,\n\t\t\trounded = "$radius.sm",\n'
     '\t\t\tbg = "$zeron.secondary.bg",\n\t\t\toverflow = "hidden",\n'
     '\t\t\tui.presence(function(): string\n\t\t\t\tlanded:get()\n\t\t\t\tlocal t = thumbs[d.did]\n'
     '\t\t\t\treturn if t and t.bitmap then `pic{t.n}` else "none"\n'
     '\t\t\tend, function(key: string): Node\n'
     '\t\t\t\tif key == "none" then\n'
     '\t\t\t\t\treturn ui.row { w_full = true, h_full = true, items = "center", justify = "center", color = "$text.tertiary", Icon { name = "palette", size = 14 } }\n'
     '\t\t\t\tend\n'
     '\t\t\t\tlocal bitmap = (thumbs[d.did] :: Thumb).bitmap\n'
     '\t\t\t\treturn ui.canvas {\n\t\t\t\t\tw = 56,\n\t\t\t\t\th = 36,\n'
     '\t\t\t\t\tdraw = function(c: Canvas)\n'
     '\t\t\t\t\t\tpcall(c.image, c, bitmap, 2, 2, 52, 32, { fit = "contain" :: any, radius = 2 })\n'
     '\t\t\t\t\tend,\n\t\t\t\t}\n'
     '\t\t\tend, { w_full = true, h_full = true }),\n\t\t}\n\tend\n\n'
     '\tlocal function Card(d: any, props: any): Node\n'),
]

# (017) Learn: a tab beside Designs and Library, and a way in from an empty gallery
GALLERY += [
    ('options = { {value="designs", label="Designs"}, {value="library", label="Library"} },',
     'options = { {value="designs", label="Designs"}, {value="library", label="Library"}, {value="learn", label="Learn"} },'),
    ('                    if which == "library" then return ui.div {} end\n',
     '                    if which == "library" or which == "learn" then return ui.div {} end\n'),
    ('                            if which == "library" then return library(width) end\n',
     '                            if which == "learn" then return require("./tab/p06_learn_view")(ui).hub({ host = "gallery", inner = function() return width:get() end }) end\n'
     '                            if which == "library" then return library(width) end\n'),
    ('\t\t\t\t\t\t\tbody = "Open a design file, .zdesign, SVG or HTML artifact (.html or .zip).",\n\t\t\t\t\t\t},\n',
     '\t\t\t\t\t\t\tbody = "Open a design file, .zdesign, SVG or HTML artifact (.html or .zip).",\n\t\t\t\t\t\t},\n'
     '\t\t\t\t\t\tui.row {\n\t\t\t\t\t\t\tw_full = true,\n\t\t\t\t\t\t\tjustify = "center",\n\t\t\t\t\t\t\tpt = "$space.3",\n'
     '\t\t\t\t\t\t\tButton {\n\t\t\t\t\t\t\t\tid = "dp-gallery-learn",\n\t\t\t\t\t\t\t\ttone = "secondary",\n\t\t\t\t\t\t\t\tsize = "sm",\n'
     '\t\t\t\t\t\t\t\tlabel = "Learn the basics",\n\t\t\t\t\t\t\t\ton_click = function()\n\t\t\t\t\t\t\t\t\tmode:set("learn")\n\t\t\t\t\t\t\t\tend,\n'
     '\t\t\t\t\t\t\t\tui.text { "Learn the basics" },\n\t\t\t\t\t\t\t},\n\t\t\t\t\t\t},\n'),
]

MARK = "-- (lane 06) Hide UI: panels read through the focus state"


def apply(root, patch):
    if parity_lib.has(root, "tab/shell.luau", MARK):
        return  # already applied to this copy
    for need in ("tab/p06_calc.luau", "tab/p06_controls.luau", "tab/ext/p06_editor_controls.luau",
                 "engine/p06_designs.luau", "p06_gallery.luau", "tab/p06_learn.luau", "tab/p06_learn_view.luau"):
        if not (root / need).is_file():
            raise FileNotFoundError(f"{need} missing: the overlay was not copied")
    patch(root, "tab/kit", KIT)
    patch(root, "tab/props", PROPS)
    patch(root, "tab/proto_panel", PROTO)
    patch(root, "tab/shell", SHELL)
    patch(root, "tab/canvas", CANVAS)
    patch(root, "engine/edit", EDIT)
    patch(root, "engine/design_file", DESIGN_FILE)
    patch(root, "service", SERVICE)
    patch(root, "engine/library", LIBRARY)
    patch(root, "gallery", GALLERY)
    parity_lib.add_permission(root, "clipboard")
