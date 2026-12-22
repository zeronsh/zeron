"""Lane 14: linked design libraries and token management (parity 092-099).

New modules (design-lab/overlay):
  engine/linked.luau            pure core: publish snapshots, link, update, diff,
                                remove, detach, local substitute, relink, paste
                                planning, token usage / cycles / moves
  engine/linked_ops.luau        edit ops over it (one undo step per call)
  engine/ext/p14_libraries.luau registry of revisions, service calls, watching
  tab/libraries.luau            Libraries tab, diff / conflict / missing dialogs,
                                variable manager, paste routing
  tab/ext/p14_libraries.luau    palette rows, context menu rows, inspector

Surgical patches below keep every original anchor inside the replacement.
"""
import re

import parity_lib

MARK = "-- (p14) linked libraries"


PASTE = re.compile(r'^(\t+)((?:edit|send)\(\{ \{ op = "paste", into = (.+?)(?:, page = .+)? \} \}, "Paste"\))$', re.M)


def wrap_pastes(root, rel, expect, src="source"):
    f = root / rel
    text = f.read_text()
    hits = list(PASTE.finditer(text))
    if len(hits) != expect:
        raise ValueError(f"{rel}: expected {expect} paste call(s), found {len(hits)}")
    for m in reversed(hits):
        ind, call, into = m.group(1), m.group(2), m.group(3)
        rep = f'{ind}require("./libraries").paste({src}, {into}, function() {MARK}\n{ind}\t{call}\n{ind}end)'
        text = text[:m.start()] + rep + text[m.end():]
    f.write_text(text)


def apply(root, patch):
    if parity_lib.has(root, "engine/ops.luau", MARK):
        return  # already applied to this copy
    for need in ("engine/linked.luau", "engine/linked_ops.luau", "engine/ext/p14_libraries.luau",
                 "tab/libraries.luau", "tab/ext/p14_libraries.luau", "tab/components_all.luau",
                 "engine/library_files.luau", "tab/library_files.luau",
                 "tab/library_nav.luau"):
        if not (root / need).is_file():
            raise FileNotFoundError(f"{need} missing: the overlay was not copied")

    # Ops: library-aware clipboard (Instances of linked libraries, alias
    # dependencies, themes) and the lane's ops.
    patch(root, "engine/ops", [
        ("\treturn { zeronDesignClip = 1, source = draft.d.did, nodes = nodes, detached = detached, boxes = bs, tokens = tokens }",
         "\t" + MARK + ": Instances of linked libraries, alias dependencies, themes\n"
         "\treturn require(\"./linked\").clip_extend(draft.d.doc, { zeronDesignClip = 1, source = draft.d.did, nodes = nodes, detached = detached, boxes = bs, tokens = tokens }, r)"),
        ("function M.run(draft: any, ops: any): { string }",
         "require(\"./linked_ops\").install(RUN, M)\n\nfunction M.run(draft: any, ops: any): { string }"),
    ])

    # Resolve: token aliases ("$other" as a value) with cycle errors.
    patch(root, "engine/resolve", [
        ("\t\t\t\treturn U.deep_copy(val)\n",
         "\t\t\t\t-- (p14) an alias: follow it, at most 16 deep (a cycle is a problem)\n"
         "\t\t\t\tlocal alias = M.reference(val)\n"
         "\t\t\t\tif alias and self.tokens[alias] then\n"
         "\t\t\t\t\tself.alias_depth = (self.alias_depth or 0) + 1\n"
         "\t\t\t\t\tif self.alias_depth > 16 then\n"
         "\t\t\t\t\t\tself.alias_depth = 0\n"
         "\t\t\t\t\t\tself:problem(node, `Token \"{name}\" is part of an alias cycle`)\n"
         "\t\t\t\t\t\treturn nil\n"
         "\t\t\t\t\tend\n"
         "\t\t\t\t\tlocal out = self:value(val, theme, node, literal)\n"
         "\t\t\t\t\tself.alias_depth = math.max((self.alias_depth or 1) - 1, 0)\n"
         "\t\t\t\t\treturn out\n"
         "\t\t\t\tend\n"
         "\t\t\t\treturn U.deep_copy(val)\n"),
    ])

    # Layers: a linked library's hidden root isn't the Design's own layer.
    patch(root, "service", [
        ("\twalk(d.doc.children, nil, 0, false)\n",
         "\twalk(require(\"./engine/linked\").local_roots(d.doc), nil, 0, false) " + MARK + " (was d.doc.children)\n"),
    ])

    # the file format: a document's `imports` become missing libraries to locate.
    patch(root, "engine/design_file", [
        ("\tdesign[M.STASH] = stash\n\treturn design, W.list()",
         "\trequire(\"./linked\").from_design_file_imports(design, stash.imports)\n\tdesign[M.STASH] = stash\n\treturn design, W.list()"),
    ])

    # The tab's source: any service call, and library events.
    patch(root, "tab/service_source", [
        ("\tsource.reload = load\n",
         "\t" + MARK + ": any service call by name, a tick on library changes\n"
         "\t-- (lib_call, not call: lane 02's source.call returns the promise)\n"
         "\tsource.lib_did = did\n"
         "\tsource.lib_call = function(name: string, args: any?, done: ((any) -> ())?, failed: ((any) -> ())?): any\n"
         "\t\tlocal a = table.clone(args or {})\n"
         "\t\tif a.did == nil then\n"
         "\t\t\ta.did = did\n"
         "\t\tend\n"
         "\t\tlocal p = service:call(name, a)\n"
         "\t\tp:after(function(r: any)\n"
         "\t\t\tif done then\n"
         "\t\t\t\tdone(r)\n"
         "\t\t\tend\n"
         "\t\tend, function(err: any)\n"
         "\t\t\tif failed then\n"
         "\t\t\t\tfailed(err)\n"
         "\t\t\telse\n"
         "\t\t\t\tsay(`{name}: {err}`)\n"
         "\t\t\tend\n"
         "\t\tend)\n"
         "\t\treturn p\n"
         "\tend\n"
         "\tsource.lib_tick = ui.state(`design.{did}.lib_tick`, 0)\n"
         "\ttable.insert(offs, service:on(\"library_changed\", function(e: any)\n"
         "\t\tsource.lib_event = e\n"
         "\t\tsource.lib_tick:set(source.lib_tick:peek() + 1)\n"
         "\t\tif source.lib_files_load then\n"
         "\t\t\tsource.lib_files_load()\n"
         "\t\tend\n"
         "\tend))\n"
         "\ttable.insert(offs, service:on(\"changed\", function(e: any)\n"
         "\t\tif type(e) == \"table\" and e.did == did then\n"
         "\t\t\tsource.lib_tick:set(source.lib_tick:peek() + 1)\n"
         "\t\t\tif source.lib_files_load then\n"
         "\t\t\t\tsource.lib_files_load()\n"
         "\t\t\tend\n"
         "\t\tend\n"
         "\tend))\n"
         "\t-- followed library files (tab/library_files.luau), until dispose\n"
         "\tdo\n"
         "\t\tlocal ok_lf, LF = pcall(function()\n"
         "\t\t\treturn require(\"./library_files\")\n"
         "\t\tend)\n"
         "\t\tif ok_lf and type(LF) == \"table\" then\n"
         "\t\t\tlocal ok_w, stop = pcall(LF.watch, source)\n"
         "\t\t\tif ok_w and type(stop) == \"function\" then\n"
         "\t\t\t\ttable.insert(offs, stop)\n"
         "\t\t\tend\n"
         "\t\tend\n"
         "\tend\n"
         "\tsource.reload = load\n"),
    ])

    # Shell: the Libraries tab beside Components, the dialogs layer, paste.
    patch(root, "tab/shell", [
        ("components = \"Components\", comments = \"Comments\"",
         "components = \"Components\", libraries = \"Libraries\", comments = \"Comments\""),
        ("\t\t\ttab_btn(\"components\", \"Components\", \"component\"),\n",
         "\t\t\ttab_btn(\"components\", \"Components\", \"component\"),\n"
         "\t\t\ttab_btn(\"libraries\", \"Libraries\", \"folder\"),\n"),
        ("\t\t\tif which == \"components\" then\n\t\t\t\treturn Components.Tab {",
         "\t\t\tif which == \"libraries\" then\n"
         "\t\t\t\treturn require(\"./libraries\").Tab {\n"
         "\t\t\t\t\tL = L,\n"
         "\t\t\t\t\tsource = source,\n"
         "\t\t\t\t\teditor = ext_ctx,\n"
         "\t\t\t\t\tapi = function(): any\n"
         "\t\t\t\t\t\treturn api\n"
         "\t\t\t\t\tend,\n"
         "\t\t\t\t}\n"
         "\t\t\tend\n"
         "\t\t\tif which == \"components\" then\n\t\t\t\treturn Components.Tab {"),
        ("\t\tui.show(function(): boolean\n\t\t\treturn shortcuts_open:get()\n\t\tend, shortcuts),\n",
         "\t\tui.show(function(): boolean\n\t\t\treturn shortcuts_open:get()\n\t\tend, shortcuts),\n"
         "\t\trequire(\"./libraries\").Dialogs { L = L, source = source, editor = ext_ctx, open_tab = function()\n"
         "\t\t\tleft_open:set(true)\n"
         "\t\t\tleft_tab:set(\"libraries\")\n"
         "\t\tend },\n"),
    ])
    # Paste from another Design asks about its libraries first (the
    # original call is the fallback). Lane 05 may have added `page = ...`.
    # (the shell knows its editor: two tabs on one Design share the source)
    wrap_pastes(root, "tab/shell.luau", 2, 'require("./libraries").for_ctx(ext_ctx, source)')
    # (the Canvas's own editor, given by lane 08's Shell patch as props.editor:
    # two tabs on one Design share the source; without it, the source)
    wrap_pastes(root, "tab/canvas.luau", 1, 'require("./libraries").for_ctx(props.editor, source)')

    # Components tab: every page's Components, not only the open page's
    # (lane 02 loads one page); linked library roots stay out.
    patch(root, "tab/components", [
        ("\tlocal L, source, api = props.L, props.source, props.api\n",
         "\tlocal L, source, api = props.L, props.source, props.api\n"
         "\tlocal All = require(\"./components_all\") " + MARK + "\n"
         "\tAll.watch(source)\n"),
        ("\t\t\t\t\ttable.insert(out, { id = it.id, name = it.name, root = r, it = it })\n"
         "\t\t\t\tend\n\t\t\tend\n\t\tend\n\t\treturn out\n",
         "\t\t\t\t\ttable.insert(out, { id = it.id, name = it.name, root = r, it = it })\n"
         "\t\t\t\tend\n\t\t\tend\n\t\tend\n\t\treturn All.extend(source, out)\n"),
        ("\t\t\ton_click = function()\n\t\t\t\tsource.selection:set({ c.id })\n",
         "\t\t\ton_click = function()\n"
         "\t\t\t\tif c.away then\n"
         "\t\t\t\t\trequire(\"./components_all\").reveal(source, c, api)\n"
         "\t\t\t\t\treturn\n"
         "\t\t\t\tend\n"
         "\t\t\t\tsource.selection:set({ c.id })\n"),
        ("\t\t\tui.text { c.name or \"Component\", text_size = 12, color = L.fg, font = Look.UI, truncate = true, min_w = 0 },\n",
         "\t\t\tif c.page_name then require(\"./components_all\").label(L, c) else\n"
         "\t\t\tui.text { c.name or \"Component\", text_size = 12, color = L.fg, font = Look.UI, truncate = true, min_w = 0 },\n"),
    ])

    parity_lib.add_tool(
        root, "design_libraries",
        "Linked design libraries and variables. action: status (did), publish (did, name?, note?), "
        "link (did, lid, rev?, decisions?), update (did, lid, rev?: also rolls back), set (did, lid, pin?, watch?), "
        "diff (did, lid, rev?), remove, detach, substitute (did, lid), relink (did, lid, to), export (lid, rev?), "
        "revisions (lid), tokens (did: usage counts and alias cycles). When link, update or relink returns "
        "needs=decisions, pass decisions as JSON {\"name\": \"existing\" | \"rename\" | {\"rename\": \"new\"}}.",
        dict(action="string", did="string", lid="string", rev="integer", to="string", name="string",
             note="string", pin="boolean", watch="boolean", decisions="string"),
        ["action"])
