"""Lane 07 Vector pen: Bezier authoring and point editing on the board.

Audit 045-051: the doc_file draws cubic segments at subpixel positions (drag pulls
symmetric handles), Enter or a double-click edits the points of a path or a
shape (rectangle, ellipse, polygon become a path in place), points, handles
and segments move, insert, delete, join and cut, smooth and corner points,
bend and straighten segments, and the inspector sets nonzero or even-odd
winding and an auto or fixed viewBox.

Overlay modules (copied into the plugin before this runs):
  tab/vector_path.luau    the pure path model and operations (tests load it)
  tab/vector_edit.luau    the board controller: pointer, keys, overlay
  engine/vector_op.luau   the `vector` hand edit (one undo step)
  tab/ext/p07_vector.luau the inspector section and palette actions

This module wires the controller into tab/canvas, lets tab/draw show a live
path while a gesture is unfinished, and registers RUN.vector in engine/ops.
Every replacement keeps its anchor so later lanes still match.
"""
from pathlib import Path

HERE = Path(__file__).resolve().parent
OVERLAY = HERE.parent / "overlay"
MODULES = ("tab/vector_path.luau", "tab/vector_edit.luau", "engine/vector_op.luau", "tab/ext/p07_vector.luau")
MARK = "(design-lab vector pen)"

ENV = '''	-- (design-lab vector pen) point editing and the Bezier pen (tab/vector_edit.luau)
	VEC = require("./vector_edit").new({
		ui = ui,
		ix = function(): any
			return ix:peek()
		end,
		view = function(): any
			return view:peek()
		end,
		root_v = function(ri: number): any
			local r = roots:peek()[ri]
			return if r then r.v else nil
		end,
		send = send,
		insert = insert,
		drop_target = function(x: number, y: number): string
			return drop_target(x, y, {})
		end,
		select = select,
		sel = sel,
		live = function(per: any?)
			if per then
				set_live(per)
			else
				clear_live()
			end
		end,
		tool = tool,
		cursor = cursor,
		source = source,
		toast = function(title: string, body: string?)
			Toast.show({ icon = "info", title = title, body = body })
		end,
		log = props.log,
		rev = vec_rev,
	})
	ui.on_cleanup(function()
		VEC.forget()
	end)

'''

CANVAS = [
    # An empty Design never gets a view (the first-sight fit needs a root), and
    # a press without a view is dropped: nothing could be drawn on a new
    # Design. The first press makes the default view (origin top left, 100 %,
    # what to_canvas assumes without one); a loading Design still fits itself.
    ("\t\tif not v or mid then\n\t\t\treturn\n\t\tend\n",
     "\t\t-- (design-lab vector pen) a new, empty Design: the default view\n"
     "\t\tif not v and not mid and size:peek().w > 0 then\n"
     "\t\t\tset_view(0, 0, 1)\n\t\t\tv = view:peek()\n\t\tend\n"
     "\t\tif not v or mid then\n\t\t\treturn\n\t\tend\n"),
    ("\tlocal pen_pts = ui.use_state({} :: { { number } })\n",
     "\tlocal pen_pts = ui.use_state({} :: { { number } })\n"
     "\t-- (design-lab vector pen) the controller, made once the edit helpers exist\n"
     "\tlocal vec_rev = ui.use_state(0)\n"
     "\tlocal VEC: any = nil\n"),
    ("\t-- The Design's colour at a Canvas point",
     ENV + "\t-- The Design's colour at a Canvas point"),
    # A press: the vector mode first (after a pan), then the tools.
    # (anchored on the pan branch's tail only: lane 04 adds a line after d.kind)
    ('\t\t\tcursor:set("grabbing")\n\t\t\treturn\n\t\tend\n',
     '\t\t\tcursor:set("grabbing")\n\t\t\treturn\n\t\tend\n'
     '\t\t-- (design-lab vector pen) points of the edited path, or the pen\n'
     '\t\tif VEC and (VEC.active() or t == "pen") and VEC.press(e, cx, cy) then\n'
     '\t\t\td.kind = "vec"\n\t\t\treturn\n\t\tend\n'),
    # A double-click on a path or shape edits its points.
    ('\t\t\tif one and one.it.t == "text" and Model.inside(one, cx, cy) then\n\t\t\t\tstart_editing(one.id)\n\t\t\t\treturn\n\t\t\tend\n',
     '\t\t\tif one and one.it.t == "text" and Model.inside(one, cx, cy) then\n\t\t\t\tstart_editing(one.id)\n\t\t\t\treturn\n\t\t\tend\n'
     '\t\t\t-- (design-lab vector pen) into a path or shape: its points\n'
     '\t\t\tif one and VEC and VEC.editable(one) and Model.inside(one, cx, cy) then\n'
     '\t\t\t\tVEC.enter(one.id)\n\t\t\t\treturn\n\t\t\tend\n'),
    # Hover without a drag.
    ("\t\tlocal d = drag\n\t\tif not d then\n\t\t\tif editing:peek() then\n\t\t\t\treturn\n\t\t\tend\n",
     "\t\tlocal d = drag\n\t\tif not d then\n\t\t\tif editing:peek() then\n\t\t\t\treturn\n\t\t\tend\n"
     "\t\t\t-- (design-lab vector pen) points and segments under the pointer\n"
     "\t\t\tif VEC and not space and VEC.hover_at(e) then\n"
     "\t\t\t\tif hover:peek() ~= nil then\n\t\t\t\t\thover:set(nil)\n\t\t\t\tend\n"
     "\t\t\t\treturn\n\t\t\tend\n"),
    # A vector drag (before the click slop: the pen's handles start at once).
    ("\t\tlocal mx, my = e.local_x - d.at_x, e.local_y - d.at_y\n",
     "\t\tif d.kind == \"vec\" then\n"
     "\t\t\tlocal vcx, vcy = to_canvas(e.local_x, e.local_y)\n"
     "\t\t\tVEC.move(e, vcx, vcy)\n\t\t\treturn\n\t\tend\n"
     "\t\tlocal mx, my = e.local_x - d.at_x, e.local_y - d.at_y\n"),
    # (without the function line: lane 04 adds a check above `local d`)
    ("\t\tlocal d = drag\n\t\tdrag = nil\n",
     "\t\tlocal d = drag\n\t\tdrag = nil\n"
     "\t\tif d and d.kind == \"vec\" then\n\t\t\tVEC.release(_e)\n\t\t\treturn\n\t\tend\n"),
    # Keys: Enter edits points; in the mode Delete, arrows, Ctrl+A/D/J, P V X, Esc.
    ("\t\tif await_key(k) then\n\t\t\treturn true\n\t\tend\n",
     "\t\tif await_key(k) then\n\t\t\treturn true\n\t\tend\n"
     "\t\t-- (design-lab vector pen)\n"
     "\t\tif VEC and VEC.key(k, sel()) then\n\t\t\treturn true\n\t\tend\n"),
    # The overlay: no box handles around a path whose points show.
    ("\t\t\tif n and not (ed and ed.id == id) then\n",
     "\t\t\tif n and not (ed and ed.id == id) and not (VEC and VEC.editing_id() == id) then\n"),
    ("\t\tif f and not ed then\n",
     "\t\tif f and not ed and not (VEC and VEC.active()) then\n"),
    ("\t\tlocal pts = pen_pts:get()\n",
     "\t\t-- (design-lab vector pen) points, handles, the pen's next segment\n"
     "\t\tif VEC then\n\t\t\tVEC.draw(c, L)\n\t\tend\n"
     "\t\tlocal pts = pen_pts:get()\n"),
]

DRAW = [
    ("\tlocal still = live == nil or (maps == nil and sizes == nil and texts == nil and hide == nil and after == nil)",
     "\tlocal still = live == nil or (maps == nil and sizes == nil and texts == nil and hide == nil and after == nil and (live :: any).shapes == nil)"),
    ("\t\t\tlocal look = paints and paints[it.id]\n",
     "\t\t\t-- (design-lab vector pen) a path being edited, before its edit lands\n"
     "\t\t\tlocal live_shape = live and (live :: any).shapes and (live :: any).shapes[it.id]\n"
     "\t\t\tif live_shape then\n\t\t\t\tit = table.clone(it)\n\t\t\t\tit.shape = live_shape\n\t\t\tend\n"
     "\t\t\tlocal look = paints and paints[it.id]\n"),
]

OPS = [
    ("M.NAMES = {}\n",
     "-- (design-lab vector pen) points, winding and viewBox of a path, a shape in place\n"
     "RUN.vector = require(\"./vector_op\")\n\nM.NAMES = {}\n"),
]


def apply(root, patch):
    root = Path(root)
    for rel in MODULES:
        dest = root / rel
        if not dest.is_file():
            src = OVERLAY / rel
            if not src.is_file():
                raise FileNotFoundError(f"{rel} missing from the overlay")
            dest.parent.mkdir(parents=True, exist_ok=True)
            dest.write_text(src.read_text())
    canvas = (root / "tab/canvas.luau").read_text()
    if MARK in canvas:
        return  # already applied to this copy
    patch(root, "tab/canvas", CANVAS)
    patch(root, "tab/draw", DRAW)
    patch(root, "engine/ops", OPS)
