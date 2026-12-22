"""Lane 23 Slides and HTML (audit 148-149, 152-154, 167).

Overlay modules (copied before this runs):
  engine/deck.luau, engine/web_deliver.luau, engine/web_motion.luau,
  engine/ext/p23_slides.luau (service calls slides, deliver, deliver_prefs;
  agent tools design_slides, design_web_export),
  tab/slides.luau (Slides panel, presenter, PDF), tab/web_export.luau,
  tab/ext/p23_slides.luau (palette, context menu, inspector).

Patches here, each keeping its anchor so later lanes still match:
  engine/ops      RUN.slides (one undo step, saved with the Design)
  engine/export   data-id for layer ids and animated layers, root marks for
                  responsive and in-view motion, Tailwind with generated CSS
                  for full documents
  tab/shell       a Slides tab in the left panel, the presenter's mount
  tab/icon_paths  the Slides icon
  manifest        design_slides, design_web_export
"""
import parity_lib

MARK = "-- (lane 23) slides"

OPS = [
    ('-- (N4) The Design\'s brief, as the person types it in the tab ("" clears).',
     MARK + ': the deck order and skipped slides (engine/deck.luau)\n'
     'function RUN.slides(draft, op)\n\trequire("./deck").run(draft, op)\nend\n\n'
     '-- (N4) The Design\'s brief, as the person types it in the tab ("" clears).'),
]

TW_SPLIT = '''local extra = tw_extra and tw_extra[item.id]
				-- (lane 23) Tailwind for a whole page: each utility class gets
				-- its own CSS rule; pictures stay in a class rule of their own
				-- so their URLs never become class names.
				if opts.twcss == true then
					local keep, raw = {}, {}
					for _, x in el.d do
						if string.find(x[2], "url(", 1, true) then
							table.insert(raw, x)
						else
							table.insert(keep, x)
							P23TW[tailwind({ x })] = x
						end
					end
					if #raw > 0 then
						local c = class_of(item.id)
						local lines = { "." .. c .. " {" }
						for _, x in raw do
							table.insert(lines, `  {x[1]}: {x[2]};`)
						end
						table.insert(lines, "}")
						table.insert(rules, table.concat(lines, "\\n"))
						extra = table.clone(extra or {})
						table.insert(extra, c)
					end
					el.d = keep
					-- hover, press and transition classes get CSS too
					for _, t in extra or {} do
						P23TWX[t] = true
					end
				end'''

IDS = '''-- (lane 23) layer ids (and every animated layer) for delivery and motion
				if opts.layerIds == true or (type(opts.motionIds) == "table" and opts.motionIds[item.id]) then
					attrs ..= ` data-id="{escape(item.id)}"`
				end
				if opts.rootMarks == true and item.p == nil and item.box then
					attrs ..= ` data-zm-root data-zm-w="{num(item.box.w)}"`
				end
				if opts.layerNames and item.name and item.name ~= "" then'''

EXPORT = [
    ('local tw = opts.css == "tailwind" and opts.scaffold == false and opts.prototype ~= true',
     'local tw = opts.css == "tailwind" and opts.scaffold == false and opts.prototype ~= true\n'
     '\tif opts.twcss == true and opts.css == "tailwind" and opts.prototype ~= true then\n\t\ttw = true\n\tend'),
    ('local rules, body = {}, {}', 'local rules, body = {}, {}\n\tlocal P23TW, P23TWX = {}, {}'),
    ('local extra = tw_extra and tw_extra[item.id]', TW_SPLIT),
    ('if opts.layerNames and item.name and item.name ~= "" then', IDS),
    ('local css = tokens .. (if tw then "" else table.concat(rules, "\\n") .. "\\n")',
     'local css = tokens .. (if tw then "" else table.concat(rules, "\\n") .. "\\n")\n'
     '\tif tw and opts.twcss == true then\n'
     '\t\tcss ..= (if #rules > 0 then table.concat(rules, "\\n") .. "\\n" else "") .. require("./web_deliver").utility_css(P23TW)\n'
     '\t\t\t.. require("./web_deliver").variant_css(P23TWX)\n'
     '\tend'),
    # A shader effect's still (engine/shader_html.luau): one matrix lays the
    # layer's box onto the still's upright box, in place of its turn and flips.
    ('local function element(item: any, written: any, parent_kind: string, parent_box: any): any\n',
     'pcall(function() (require("./shader_html") :: any).MATRIX = true end) ' + MARK + '\n'
     'local function element(item: any, written: any, parent_kind: string, parent_box: any): any\n'),
    ('\tlocal tf = {}\n\tif item.rot then\n',
     '\tlocal tf = {}\n\tif item.p23m then\n\t\ttable.insert(tf, item.p23m)\n\tend\n\tif item.rot and not item.p23m then\n'),
    ('\tif node.flipX == true or node.flipY == true then\n',
     '\tif (node.flipX == true or node.flipY == true) and not item.p23m then\n'),
    # (the document being written: its effect stills' urls and the Design's links)
    ('\tlocal scaffold = opts.scaffold ~= false or proto\n',
     '\tlocal scaffold = opts.scaffold ~= false or proto\n'
     '\tpcall(function() require("./shader_html").begin(doc, opts) end) ' + MARK + '\n'),
]

# The Code panel / agent `code` call: a full page (scaffold) in Tailwind keeps
# Tailwind classes, with generated CSS so it renders without a CDN (lane 30's 194).
SERVICE = [
    ('\t\tscaffold = args.scaffold == true,\n',
     '\t\tscaffold = args.scaffold == true,\n'
     '\t\ttwcss = args.scaffold == true and args.css ~= "css", ' + MARK + '\n'),
]

SHELL = [
    # (01 integration) the line's tail only: lane 14 adds libraries to the table
    ('comments = "Comments", history = "History" }\n',
     'comments = "Comments", history = "History" }\n'
     '\tTAB_NAMES.slides = "Slides" ' + MARK + '\n'),
    ('tab_btn("layers", "Layers", "layers"),',
     'tab_btn("layers", "Layers", "layers"),\n\t\t\ttab_btn("slides", "Slides", "slides"),'),
    ('if which == "history" then',
     'if which == "slides" then\n'
     '\t\t\t\treturn require("./slides").Panel({ L = L, source = source, api = function(): any\n'
     '\t\t\t\t\treturn api\n\t\t\t\tend })\n\t\t\tend\n'
     '\t\t\tif which == "history" then'),
    ("\t\t-- (step 6 P4) the inline Preview's island",
     '\t\trequire("./slides").Mount({ L = L, source = source, api = function(): any\n'
     '\t\t\treturn api\n\t\tend }),\n'
     "\t\t-- (step 6 P4) the inline Preview's island"),
]

ICON = (
    'return {\n',
    'return {\n\t-- (lane 23) Lucide presentation\n'
    '\tslides = "<path d=\\"M2 3h20M21 3v11a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V3M7 21l5-5 5 5\\"/>",\n',
)


def apply(root, patch):
    if parity_lib.has(root, "engine/ops.luau", MARK):
        return  # applied already (a re-run on the same copy)
    for need in ("engine/deck.luau", "engine/web_deliver.luau", "engine/web_motion.luau",
                 "engine/ext/p23_slides.luau", "engine/shader_html.luau", "tab/slides.luau", "tab/web_export.luau", "tab/ext/p23_slides.luau"):
        if not (root / need).is_file():
            raise FileNotFoundError(f"{need} missing: the overlay was not copied")
    patch(root, "engine/ops", OPS)
    patch(root, "engine/export", EXPORT)
    patch(root, "service", SERVICE)
    patch(root, "tab/shell", SHELL)
    text = (root / "tab/icon_paths.luau").read_text()
    if text.count(ICON[0]) != 1:
        raise ValueError("tab/icon_paths: expected one 'return {'")
    (root / "tab/icon_paths.luau").write_text(text.replace(ICON[0], ICON[1]))
    parity_lib.add_tool(
        root, "design_slides",
        "Read or reorder a design's slides (its visible top-level frames that are not components) without changing "
        "layer order. action: list (default), order (ids = full order), move (ids before `before`, or last), "
        "skip or unskip (ids), reset. scope page (default, current or `page`) or document. "
        "Pass expectedVersion for edits; each edit is one undo step.",
        {"did": "string", "action": "string", "ids": {"type": "array", "items": {"type": "string"}},
         "before": "string", "scope": "string", "page": "string", "expectedVersion": "integer"},
        ["did"])
    parity_lib.add_tool(
        root, "design_web_export",
        "Write frames as a web page to a folder: index.html plus assets/. ids (default: the page's slide frames) "
        "or scope page|document. css css|tailwind (classes with generated CSS), assets embed|relative|absolute|keep, "
        "center, names, ids_attr, fonts. Motion from design_timeline plays as CSS: motion (default true), trigger "
        "load|view, stagger (ms per layer), responsive (frames fit the window). folder is relative to the chat's "
        "design-exports or a project path. Returns path and preflight notes.",
        {"did": "string", "ids": {"type": "array", "items": {"type": "string"}}, "scope": "string", "page": "string",
         "css": "string", "assets": "string", "center": "boolean", "names": "boolean", "ids_attr": "boolean",
         "fonts": "boolean", "motion": "boolean", "trigger": "string", "stagger": "integer", "responsive": "boolean",
         "folder": "string", "name": "string"},
        ["did"])
