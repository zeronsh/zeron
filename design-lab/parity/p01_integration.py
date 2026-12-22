"""Lane 01 Integration: the shared editor and service extension points.

Installs the call sites for tab/parity_ext.luau and engine/parity_ext.luau
(overlay modules) in the assembled shell and service, so other lanes add
palette rows, context menu rows, keys, inspector sections and service calls
from their own tab/ext/pNN_*.luau and engine/ext/pNN_*.luau without editing
shared files. The loader writes the two index files after every lane.
"""
import parity_lib

CTX = '''local Ext = require("./parity_ext")
	-- Shared with every parity extension (reports/CONTRACT-01.md).
	local ext_ctx = {
		source = source, edit = edit, L = L, Kit = Kit, Look = Look, tool = tool, dark = props.dark,
		selection = function(): { string }
			return source.selection:peek() or {}
		end,
		api = function(): any
			return api
		end,
		toast = function(text: string, body: string?, tone: string?)
			Toast.show({ title = text, body = body, tone = tone :: any })
		end,
	}
	'''

SHELL = [
    ("local copy_as_open = ui.use_state(false)", CTX + "local copy_as_open = ui.use_state(false)"),
    ("\t\treturn items\n\tend\n\n\t-- Islands",
     "\t\tExt.context_menu(ext_ctx, ids, items)\n\t\treturn items\n\tend\n\n\t-- Islands"),
    ('require("./lab").actions(source, sel_ids, edit, acts)',
     'require("./lab").actions(source, sel_ids, edit, acts)\n\t\tExt.actions(ext_ctx, acts)'),
    ("\t\t\t-- anything else: the Canvas's shortcuts (Shift+1, Delete, V, …)",
     "\t\t\tif Ext.key(ext_ctx, k) then\n\t\t\t\treturn true\n\t\t\tend\n"
     "\t\t\t-- anything else: the Canvas's shortcuts (Shift+1, Delete, V, …)"),
    ("groups = SHORTCUTS, left = centred(600) }",
     "groups = Ext.shortcuts(ext_ctx, SHORTCUTS), left = centred(600) }"),
    # Extension inspector sections: on the Design tab only, a "top" slot before
    # Props (selection-specific controls) and a "bottom" slot after it.
    ("\t\t\t\treturn ui.component(function(): Node\n\t\t\t\t\treturn Props.Props {",
     "\t\t\t\treturn ui.column { w_full = true, Ext.inspector(ext_ctx, \"top\"), ui.component(function(): Node\n"
     "\t\t\t\t\treturn Props.Props {"),
    ("\t\t\t\tend)({})\n\t\t\tend, { w_full = true }),\n\t\t},\n\t})\n\n\t-- The zoom pill",
     "\t\t\t\tend)({}), Ext.inspector(ext_ctx, \"bottom\") }\n\t\t\tend, { w_full = true }),\n\t\t},\n\t})\n\n\t-- The zoom pill"),
]

SERVICE = [
    ("Library.install(zeron, serve, emit, held, exclusive, tell_changed)",
     "Library.install(zeron, serve, emit, held, exclusive, tell_changed)\n"
     "require(\"./engine/parity_ext\").install(nil, { zeron = zeron, serve = serve, emit = emit, held = held, "
     "exclusive = exclusive, tell_changed = tell_changed })"),
]


def apply(root, patch):
    if parity_lib.has(root, "tab/shell.luau", "local Ext = require(\"./parity_ext\")"):
        return  # already applied (a re-run on the same copy)
    for need in ("tab/parity_ext.luau", "engine/parity_ext.luau"):
        if not (root / need).is_file():
            raise FileNotFoundError(f"{need} missing: the overlay was not copied")
    patch(root, "tab/shell", SHELL)
    patch(root, "service", SERVICE)
