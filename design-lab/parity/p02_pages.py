"""Lane 02: first-class pages, page-scoped camera/selection, document search by
name, text, layer ID and type, stable design:<did>/<page>/<id> links, cross-page
references and the file format page round trip (audit 013, 014, 015).

Contract: reports/pages.md. New modules come from the overlay:
engine/doc_pages.luau (pure model), engine/page_state.luau, engine/ext/p02_pages.luau
(service calls and agent tools, installed by lane 01's hub), tab/page_source.luau,
tab/page_nav.luau, tab/page_find.luau and tab/ext/p02_pages.luau (palette, menu, keys).
the file format import/export of pages lives in the overlay's engine/design_file.luau.
"""
import parity_lib

MARK = "-- (lane 02) pages"

SCENE_PAGE = '''	-- (lane 02) pages: an opening load shows one page, its roots and the
	-- linked libraries (engine/ext/p02_pages.luau)
	local p02_children = nil
	if not want and d.doc.pages ~= nil and (type(args.page) == "string" or args.page_current == true) then
		local P02 = require("./engine/ext/p02_pages")
		local Pg = require("./engine/doc_pages")
		local pick = if type(args.page) == "string" then Pg.get(d.doc, args.page) else nil
		local pid = if pick and pick.id == args.page then pick.id else P02.current(d)
		ids, p02_children = P02.page_ids(d, ids, pid)
	end
	local removed = {}'''

SERVICE = [
    ("\tlocal removed = {}", SCENE_PAGE),
    ('require("./engine/overview")(d.doc.children)', 'require("./engine/overview")(p02_children or d.doc.children)'),
    ('serve("scene", M.scene, true)', '''do -- (lane 02) pages: scene answers carry the pages and each root's page
	local scene0 = M.scene
	M.scene = function(args: any): any
		return require("./engine/ext/p02_pages").scene(scene0, args)
	end
end
serve("scene", M.scene, true)'''),
    ("\treturn { version = d.version, nodes = nodes }",
     '\treturn require("./engine/ext/p02_pages").tree(d, { version = d.version, nodes = nodes })'),
]

DESIGNS = [
    ("function M.commit(d: any, label: string, by: string, chat: string?, join: boolean?, quiet: boolean?): any?\n\td.dirty_all = true",
     "function M.commit(d: any, label: string, by: string, chat: string?, join: boolean?, quiet: boolean?): any?\n"
     "\t" + MARK + ": new roots land on the window's current page\n"
     "\tif d.before and d.before.roots then\n"
     "\t\tlocal before = d.before.roots\n"
     "\t\trequire(\"./doc_pages\").adopt(d.doc, require(\"./page_state\").current[d.did], function(id: string): boolean\n"
     "\t\t\treturn before[id] == nil\n"
     "\t\tend)\n"
     "\tend\n"
     "\td.dirty_all = true"),
]

EDIT = [("local ALWAYS = { type = true,", "local ALWAYS = { page = true, type = true,"),
        # FindEmptySpace looks for room on one page: `from`'s, else the window's.
        ("\t\ttable.insert(boxes, r.__box)",
         "\t\t" + MARK + ": only this page's roots take room\n"
         "\t\tif require(\"./ext/p02_pages\").same_page(self.d, r.id, w.from) then\n"
         "\t\t\ttable.insert(boxes, r.__box)\n\t\tend")]

AGENT = [('env.Get = api("Get", function(id: any, opts: any, visiting: any)',
          '\t' + MARK + ': Pages(), PageOf, PageRef, AddPage, RenamePage, MoveToPage\n'
          '\trequire("./ext/p02_pages").agent_env(env, api, draft)\n'
          '\tenv.Get = api("Get", function(id: any, opts: any, visiting: any)'),
         # The overlap lint: only frames on one page can overlap; library roots never.
         ('and (n.type == "frame" or n.type == "instance") and n.enabled ~= false then',
          'and (n.type == "frame" or n.type == "instance") and n.enabled ~= false and n.linked == nil then'),
         ("\tlocal pairs_, seen = {}, {}",
          "\tlocal pairs_, seen = {}, {}\n\t" + MARK + ": frames on other pages share the Canvas space, not the view\n"
          "\tlocal p02_pg = require(\"./doc_pages\").root_pages(d.doc)"),
         ("if other ~= id and b and not seen[key] then",
          "if other ~= id and b and not seen[key] and p02_pg[other] == p02_pg[id] then")]

SOURCE = [
    ('local Stream = require("./streaming")',
     'local Stream = require("./streaming")\n\t' + MARK + ': only the current page\'s roots (page_source.luau)\n'
     '\tlocal PS = require("./page_source").new(did)'),
    ('    local function take(reply: any, initial: boolean?)\n\t\tif disposed or type(reply) ~= "table" then\n\t\t\treturn\n\t\tend',
     '    local function take(reply: any, initial: boolean?)\n\t\tif disposed or type(reply) ~= "table" then\n\t\t\treturn\n\t\tend\n'
     '\t\treply = PS.filter(reply, initial)'),
    ('service:call("scene", {did=did, opening=true, max_bytes=MAX_BYTES})',
     'service:call("scene", PS.args({did=did, opening=true, max_bytes=MAX_BYTES}))'),
    ("\tsource.tree = tree", "\tsource.tree = tree\n\tPS.attach_tree(tree)"),
    ("tree:set(r.nodes)", "tree:set(PS.tree(r))"),
]

# Appended after the source table is made (its line differs between lanes).
SOURCE_ATTACH = ("\tlocal source = { roots = roots, selection = selection,", None)

SHELL = [
    ("Layers.Layers { L = L, source = source, hover = hover },",
     "require(\"./page_nav\").Panel { L = L, source = source, api = function(): any\n"
     "\t\t\t\t\treturn api\n"
     "\t\t\t\tend },\n"
     "\t\t\t\tLayers.Layers { L = L, source = source, hover = hover },"),
    (("local find_hits = ui.computed(function(): { any }", "\tlocal function find_close()"),
     "local find_scope = ui.use_state(\"page\")\n"
     "\t" + MARK + ": Find over the current page or every page, by name, text, #id, type:, page:\n"
     "\tlocal find_meta = { total = 0 }\n"
     "\t-- an agent's page switch or reveal (design_pages switch, design_search reveal, page_reveal)\n"
     "\tui.effect(function()\n"
     "\t\tlocal rv = if source.page_reveal then source.page_reveal:get() else nil\n"
     "\t\tif not rv then\n\t\t\treturn\n\t\tend\n"
     "\t\tui.after(0, function()\n"
     "\t\t\tlocal Nav = require(\"./page_nav\")\n"
     "\t\t\tlocal get = function(): any\n\t\t\t\treturn api\n\t\t\tend\n"
     "\t\t\tif rv.page and rv.page ~= source.page:peek() then\n"
     "\t\t\t\tNav.switch(source, get, rv.page, { reveal = rv.id })\n"
     "\t\t\telseif rv.id then\n"
     "\t\t\t\tNav.reveal(source, get, rv.id)\n"
     "\t\t\tend\n"
     "\t\tend)\n"
     "\tend)\n"
     "\t-- the first page opens where it was left; the view is saved as it settles\n"
     "\trequire(\"./page_nav\").keep_view(source, function(): any\n\t\treturn api\n\tend)\n"
     "\tlocal find_hits = ui.computed(function(): { any }\n"
     "\t\tlocal r = require(\"./page_find\").hits(source, find_q:get(), find_scope:get())\n"
     "\t\tfind_meta.total = r.total or 0\n"
     "\t\treturn r.hits\n"
     "\tend)\n"),
    ("\tlocal function find_show(n: any?)\n\t\tif not n then\n\t\t\treturn\n\t\tend",
     "\tlocal function find_show(n: any?)\n\t\tif not n or n.other then\n\t\t\treturn\n\t\tend"),
    ("\t\tif api then\n\t\t\tui.after(0, function()\n\t\t\t\tapi.zoom_to_root(n.id)\n\t\t\tend)\n\t\tend",
     "\t\tif api then\n\t\t\tui.after(0, function()\n"
     "\t\t\t\trequire(\"./page_nav\").reveal(source, function(): any\n\t\t\t\t\treturn api\n\t\t\t\tend, n.id, n.other)\n"
     "\t\t\tend)\n\t\tend"),
    ('return if n == 0 then "No results" else `{math.min(find_at:get(), n)} of {n}`',
     'local total = math.max(find_meta.total, n)\n'
     '\t\t\t\t\t\tif n == 0 then\n\t\t\t\t\t\t\treturn "No results"\n\t\t\t\t\t\tend\n'
     '\t\t\t\t\t\treturn if total > n then `{math.min(find_at:get(), n)} of {n}, {total} found` else `{math.min(find_at:get(), n)} of {n}`'),
    ('ui.div { shrink = 0, Kit.icon_btn(L, { icon = "x", label = "Close", size = 24, icon_size = 14, color = L.faint, on_click = find_close }) },',
     'ui.show(function(): boolean\n'
     '\t\t\t\t\treturn source.pages ~= nil and #source.pages:get() > 1\n'
     '\t\t\t\tend, ui.div { shrink = 0, Kit.icon_btn(L, { id = "find-scope", icon = "layers", label = "Search all pages  Alt A", size = 24, icon_size = 14, color = L.faint,\n'
     '\t\t\t\t\ton = function(): boolean\n\t\t\t\t\t\treturn find_scope:get() == "document"\n\t\t\t\t\tend,\n'
     '\t\t\t\t\ton_click = function()\n\t\t\t\t\t\tfind_scope:set(if find_scope:peek() == "document" then "page" else "document")\n\t\t\t\t\t\tfind_at:set(1)\n\t\t\t\t\tend }) }),\n'
     '\t\t\t\tui.div { shrink = 0, Kit.icon_btn(L, { icon = "x", label = "Close", size = 24, icon_size = 14, color = L.faint, on_click = find_close }) },'),
    ("\t\t\t\t\t\tif k.key == \"Escape\" then\n\t\t\t\t\t\t\tfind_close()\n\t\t\t\t\t\t\treturn true",
     "\t\t\t\t\t\tif k.alt and (k.key == \"a\" or k.key == \"A\") then\n"
     "\t\t\t\t\t\t\tfind_scope:set(if find_scope:peek() == \"document\" then \"page\" else \"document\")\n"
     "\t\t\t\t\t\t\tfind_at:set(1)\n\t\t\t\t\t\t\treturn true\n\t\t\t\t\t\tend\n"
     "\t\t\t\t\t\tif k.key == \"Escape\" then\n\t\t\t\t\t\t\tfind_close()\n\t\t\t\t\t\t\treturn true"),
]

TOOLS = [
    ("design_pages",
     "List or change a Design's pages. No action: pages with root counts, the window's current page, cross-page "
     "references and a design:<did>/<page> link. Actions add (name, at), rename (id, name), duplicate (id), delete (id; its "
     "layers go, undoable), move (id, to = 1-based position), assign (ids = top-level layer ids, page) and switch (id: the "
     "window shows that page). id and page take a page id, exact name or 1-based index. Pass expectedVersion to catch other "
     "edits. In design_execute: Pages(), PageOf(id), PageRef(id), AddPage(name), RenamePage(page, name), MoveToPage(ids, page), "
     "and Insert a top-level node with page = id or name (new top-level nodes otherwise land on the current page).",
     dict(did="string", action="string", id="string", name="string", at="integer", to="integer",
          ids={"type": "array", "items": {"type": "string"}}, page="string", expectedVersion="integer"), []),
    ("design_search",
     "Find layers in a Design by name and text (every word must match), by layer ID (#id or the exact id), by type "
     "(type:text, type:frame; unnamed layers match by their type), on one page (page:Name or scope=page with page) or the "
     "whole document (default). Also takes a design:<did>/<page>/<id> link to resolve exactly that layer. Each hit has id, "
     "page, page_name, root, name or type label, text, match and ref (a design: link others can paste). total is exact; "
     "page through with limit (max 500) and offset. reveal=true shows the first hit in the window.",
     dict(did="string", query="string", scope="string", page="string",
          types={"type": "array", "items": {"type": "string"}}, limit="integer", offset="integer", reveal="boolean"),
     ["query"]),
]

# The palette asks for its actions once, at mount: rows built then keep the page
# list, the current page and the selection of that moment. Ask again each time it
# opens, and key the rows by that generation so none keeps a stale action.
PALETTE = [("\tlocal acts = props.actions()\n\tlocal shown = ui.computed(function(): { number }\n\t\tlocal s = string.lower(q:get())\n",
            "\tlocal acts = props.actions()\n\tlocal p02_open, p02_gen = false, 0\n"
            "\tlocal shown = ui.computed(function(): { number }\n\t\tlocal s = string.lower(q:get())\n"
            "\t\tlocal p02_now = props.open:get() and true or false\n"
            "\t\tif p02_now and not p02_open then\n\t\t\tacts = props.actions()\n\t\t\tp02_gen += 1\n\t\tend\n"
            "\t\tp02_open = p02_now\n"),
           ("\t\treturn table.concat(parts, \",\")\n", "\t\treturn p02_gen .. \":\" .. table.concat(parts, \",\")\n")]


def apply(root, patch):
    if parity_lib.has(root, "tab/service_source.luau", "require(\"./page_source\")"):
        return  # already applied to this copy
    for need in ("engine/doc_pages.luau", "engine/page_state.luau", "engine/ext/p02_pages.luau",
                 "tab/page_source.luau", "tab/page_nav.luau", "tab/page_find.luau", "tab/ext/p02_pages.luau"):
        if not (root / need).is_file():
            raise FileNotFoundError(f"{need} missing: the overlay was not copied")
    patch(root, "service", SERVICE)
    patch(root, "engine/designs", DESIGNS)
    patch(root, "engine/edit", EDIT)
    patch(root, "engine/agent", AGENT)
    # The source table's line is long and lanes may extend it: attach after it.
    src = root / "tab/service_source.luau"
    text = src.read_text()
    start = text.index(SOURCE_ATTACH[0])
    end = text.index("\n", start)
    if text.count(SOURCE_ATTACH[0]) != 1:
        raise ValueError("tab/service_source: ambiguous source table")
    text = text[:end + 1] + "\t" + MARK + "\n\tsource.did = did\n\tPS.reload = load\n\tPS.attach(source, service, offs)\n" + text[end + 1:]
    src.write_text(text)
    patch(root, "tab/service_source", SOURCE)
    patch(root, "tab/shell", SHELL)
    patch(root, "tab/palette", PALETTE)
    for name, desc, fields, required in TOOLS:
        parity_lib.add_tool(root, name, desc, fields, required)
    with parity_lib.manifest(root) as m:
        t = parity_lib.tool(m, "design_execute")
        if t:
            t["description"] += (" Pages: Pages(), PageOf(id), MoveToPage(ids, page), AddPage(name); Insert a top-level node "
                                 "with page = id or name. design_search finds layers by name, text, #id or type: across pages.")
