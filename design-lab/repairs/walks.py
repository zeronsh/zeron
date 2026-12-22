"""`scene` and `tree` look for Components and variants only in the Screens an edit changed (overlay/engine/doc_walks.luau)."""

MARK = "-- (lab-perf/edit walks)"

RESOLVE = [
    ("\tself.comp_order = {}\n\tM.walk(doc.children, function(n)\n",
     "\tself.comp_order = {}\n"
     "\tlocal found = if type(opts) == \"table\" then opts.comps else nil " + MARK + " (engine/doc_walks.luau)\n"
     "\tif found then -- (shared between answers: nothing may write to these two tables or their nodes)\n"
     "\t\tself.components, self.comp_order = found.by, found.order\n"
     "\tend\n"
     "\tM.walk(if found then nil else doc.children, function(n)\n"),
]

EDIT = [
    ("function M.draft(d: any): any\n",
     "function M.draft(d: any): any\n"
     "\td.drafting = true " + MARK + " until it is committed or rolled back\n"),
]

DESIGNS = [
    ("\tlocal undo, changed = between(d.before, after)\n\tif not undo then\n\t\treturn nil\n\tend\n"
     "\tlocal redo = between(after, d.before)\n\td.version += 1\n",
     "\tlocal undo, changed = between(d.before, after)\n"
     "\tif not undo then\n"
     "\t\td.drafting = nil " + MARK + "\n"
     "\t\treturn nil\n\tend\n"
     "\tlocal redo = between(after, d.before)\n\td.version += 1\n"),
    ("\tlocal old_parts = d.before\n\td.before = after\n",
     "\tlocal old_parts = d.before\n\td.before = after\n\td.drafting = nil " + MARK + "\n"),
    ("\t\tdoc.variations = json.decode(d.before.vars)\n\tend\n\td.doc = doc\nend\n\nlocal function step_back_locked",
     "\t\tdoc.variations = json.decode(d.before.vars)\n\tend\n\td.doc = doc\n"
     "\td.drafting = nil " + MARK + "\nend\n\nlocal function step_back_locked"),
]

SERVICE = [
    ("\tlocal r = Resolve.new(d.doc, theme, {\n",
     "\tlocal found = require(\"./engine/doc_walks\").of(d, M.design_lock == nil or M.design_lock:busy(d.did)) " + MARK + "\n"
     "\tlocal r = Resolve.new(d.doc, theme, {\n"
     "\t\tcomps = found.comps,\n"),
    ("\tlocal vs_all = Proto.variant_sets(d.doc)\n\tlocal vsets = vs_all.of\n",
     "\tlocal vs_all = found.vs\n\tlocal vsets = vs_all.of\n"),
    ("\tlocal nodes = {}\n\tlocal r = Resolve.new(d.doc, d.view_theme)\n\t-- (GIF layers)",
     "\tlocal nodes = {}\n"
     "\tlocal r = Resolve.new(d.doc, d.view_theme, { comps = require(\"./engine/doc_walks\").of(d, M.design_lock:busy(d.did)).comps }) " + MARK + "\n"
     "\t-- (GIF layers)"),
]


def apply(root, patch):
    f = root / "service.luau"
    if not f.is_file() or MARK in f.read_text():
        return  # not an assembled plugin (the loader test's stand-in tree), or applied already
    patch(root, "engine/resolve", RESOLVE)
    patch(root, "engine/edit", EDIT)
    patch(root, "engine/designs", DESIGNS)
    patch(root, "service", SERVICE)
