"""Live shader fills on the board (overlay/tab/motion.luau).

`integrate(root, patch)` runs on the integrated Luau, before ids are
normalized, with build.py's `patch`. It changes four files:

- engine/scene.luau: an image paint whose url is `lab:shader/<id>` or
  `lab:preset/<id>` also carries `live = "<kind>/<id>"`. Images.resolve maps
  the url to `img:<key>` in `src`, so the scene keeps the library id beside it.
- tab/draw.luau: while a board draws, a live paint takes motion's current
  frame in place of the stored poster.
- tab/canvas.luau: each board attaches to motion while mounted and draws its
  items (and the lifted ones) inside `Motion.board`.
- tab/shell.luau: the top right bar shows Pause/Play when a live fill shows.

Frames come from the service's `live_frame` call. Nothing is written to the
document and nothing is stored.
"""

LIVE_ID = (
    'local live = if #url <= 160 then (string.match(url, "^lab:(shader/[%w%-_%.]+)$")'
    ' or string.match(url, "^lab:(preset/[%w%-_%.]+)$")) else nil'
    '\n\t\tif live and v[SavedNames.KEY] then live = require("./live_key")(live, v[SavedNames.KEY]) end'
)


EDITS = [
    ("engine/scene", [
        ('return { k = "image", src = src, mode = mode, op = op, gif = if gif then true else nil }',
         "-- (A library shader or preset: the board animates it, tab/motion.luau.)\n"
         "\t\t" + LIVE_ID + "\n"
         '\t\treturn { k = "image", src = src, mode = mode, op = op, gif = if gif then true else nil, live = live }'),
    ]),
    ("tab/draw", [
        ("local M = {}\n\n-- Pictures kept in zeron.db",
         'local M = {}\nlocal Motion = require("./motion")\n\n-- Pictures kept in zeron.db'),
        ('\t\t\tlocal bitmap = nil\n\t\t\tif string.sub(src, 1, 4) == "img:" then',
         "\t\t\t-- (a live shader on the board: its current frame, tab/motion.luau)\n"
         "\t\t\tlocal bitmap = if p.live then Motion.frame(p.live) else nil\n"
         '\t\t\tif bitmap == nil and string.sub(src, 1, 4) == "img:" then'),
    ]),
    ("tab/canvas", [
        ("local function set_view(x: number, y: number, zoom: number)",
         "local function set_view(x: number, y: number, zoom: number)\n\t\tMotion.interact()"),
        ('local Draw = require("./draw")\n', 'local Draw = require("./draw")\nlocal Motion = require("./motion")\n'),
        ("\tlocal size = ui.use_state({ w = 0, h = 0 })\n",
         "\tlocal size = ui.use_state({ w = 0, h = 0 })\n"
         "\t-- (live shader fills move while this board shows them)\n"
         '\tui.on_cleanup(Motion.attach({ roots = roots, view = view, size = size }))\n'),
        ("Draw.draw_root(c, root, item.live or false)\n\t\t\t\tnote(perf.items",
         'Motion.board(Draw.draw_root, c, root, item.live or false)\n\t\t\t\tnote(perf.items'),
        ("\t\t\t\tDraw.draw_root(c, item)\n\t\t\t\tfor _ = 1, n do",
         '\t\t\t\tMotion.board(Draw.draw_root, c, item)\n\t\t\t\tfor _ = 1, n do'),
    ]),
    ("tab/shell", [
        ('local Draw = require("./draw")\n', 'local Draw = require("./draw")\nlocal Motion = require("./motion")\n'),
        ("\t\t-- ▶ Play (Ctrl+Enter); several flows: which one.\n",
         "\t\t-- Pause or play live shader fills (tab/motion.luau), when there are any.\n"
         '\t\tMotion.Toggle(L, source, Kit),\n'
         "\t\t-- ▶ Play (Ctrl+Enter); several flows: which one.\n"),
    ]),
]


def integrate(root, patch):
    for path, replacements in EDITS:
        patch(root, path, replacements)
