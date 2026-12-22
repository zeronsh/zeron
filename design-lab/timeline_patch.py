"""Keyframe timeline on the board (overlay/tab/timeline.luau).

`integrate(root, patch)` runs on the integrated Luau after every other
extension (board, pan, comments, live, font, speed) and before ids are
normalized, with build.py's `patch`. It changes three files:

- tab/draw.luau: a live state's `ops[id]` multiplies that node's opacity
  (and its descendants', its closing stroke's), as `maps[id]` moves it.
- tab/canvas.luau: each board attaches to the timeline while mounted and
  draws its roots through `Timeline.drawer(source.did)` inside `Motion.board`
  (live shader frames keep working; Speed's draw_root is the one called).
- tab/shell.luau: the top right bar shows the timeline button before the
  live-fill toggle; the floating timeline sits above the bottom edge.

Tracks are kept in the plugin's database (table `design_timeline`), never in
the Design; see the schema at the top of overlay/tab/timeline.luau.
"""

REQUIRE = 'local Draw = require("./draw")\nlocal Motion = require("./motion")\n'
REQUIRED = REQUIRE + 'local Timeline = require("./timeline")\n'

EDITS = [
    ("tab/draw", [
        ("\t\t\tlocal my_op = op * (it.op or 1)\n",
         "\t\t\t-- (a timeline's pose: its opacity, tab/timeline.luau)\n"
         "\t\t\tlocal pose_ops = live and (live :: any).ops\n"
         "\t\t\tlocal pose_op = if pose_ops then pose_ops[it.id] else nil\n"
         "\t\t\tif pose_op then\n"
         "\t\t\t\tit = table.clone(it)\n"
         "\t\t\t\tit.op = (it.op or 1) * pose_op\n"
         "\t\t\tend\n"
         "\t\t\tlocal my_op = op * (it.op or 1)\n"),
    ]),
    ("tab/canvas", [
        (REQUIRE, REQUIRED),
        ("\tui.on_cleanup(Motion.attach({ roots = roots, view = view, size = size }))\n",
         "\tui.on_cleanup(Motion.attach({ roots = roots, view = view, size = size }))\n"
         "\t-- (keyframed layers move while the timeline is open, tab/timeline.luau)\n"
         "\tui.on_cleanup(Timeline.attach({ roots = roots, did = (source :: any).did }))\n"),
        ("Motion.board(Draw.draw_root, c, root, item.live or false)",
         "Motion.board(Timeline.drawer((source :: any).did), c, root, item.live or false)"),
    ]),
    ("tab/shell", [
        (REQUIRE, REQUIRED),
        ("\t\tMotion.Toggle(L, source, Kit),\n",
         "\t\t-- Keyframe timeline (tab/timeline.luau).\n"
         "\t\tTimeline.Button(L, source, Kit),\n"
         "\t\tMotion.Toggle(L, source, Kit),\n"),
        ("\t\tzoom,\n\t\t-- Play: over the editor",
         "\t\tzoom,\n"
         "\t\tTimeline.Panel(L, source, Kit, centred(Timeline.PANEL_W)),\n"
         "\t\t-- Play: over the editor"),
    ]),
]

CHANGED = {"tab/draw.luau", "tab/canvas.luau", "tab/shell.luau"}


def integrate(root, patch):
    if not (root / "tab/timeline.luau").is_file():
        raise ValueError("tab/timeline.luau missing: copy design-lab/overlay first")
    if not (root / "tab/motion.luau").is_file():
        raise ValueError("timeline_patch needs live_patch (tab/motion.luau) applied first")
    # (the replacements keep their anchors: refuse a second run before writing)
    if 'require("./timeline")' in (root / "tab/canvas.luau").read_text() or \
            "pose_ops" in (root / "tab/draw.luau").read_text():
        raise ValueError("timeline_patch already applied")
    for path, replacements in EDITS:
        patch(root, path, replacements)
