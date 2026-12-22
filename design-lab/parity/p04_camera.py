"""Lane 04 Camera: zoom tools, momentum, wheel preferences, pixel grid,
pixel rounding, snapping preferences and configurable nudges
(audit 019-022, 033-035, 040).

New modules ship in the overlay (tab/cam.luau, tab/cam_prefs.luau,
tab/cam_math.luau, tab/cam_glide.luau, tab/ext/p04_camera.luau). This file
adds the call sites in the assembled canvas and shell: one-line hooks, each
anchored on text that appears once, keeping the original text in the
replacement wherever later lanes may anchor on it.
"""

T = "\t"

CANVAS = [
    # The camera controller beside the wheel animation; reduced motion also
    # follows the camera preference.
    ("local wheel, cancel_wheel = require(\"./wheel\")(ui, view, present_view, AgentFx.reduced, ZOOM_MIN, ZOOM_MAX)\n",
     "local Cam: any = require(\"./cam\")\n"
     "\tlocal wheel, cancel_wheel = require(\"./wheel\")(ui, view, present_view, Cam.reduced, ZOOM_MIN, ZOOM_MAX)\n"
     "\tlocal cam = Cam.attach({ view = view, size = size, present = present_view, cancel_wheel = cancel_wheel,"
     " wheel = function(f: number, x: number, y: number) wheel(f, x, y) end, lo = ZOOM_MIN, hi = ZOOM_MAX,"
     " look = function(): any return look() end, tab_id = tab_id, insets = props.insets })\n"
     "\tui.on_cleanup(cam.dispose)\n"),
    # Any direct view change stops a glide.
    ("    local function set_view(x: number, y: number, zoom: number)\n        cancel_wheel()\n",
     "    local function set_view(x: number, y: number, zoom: number)\n        cancel_wheel()\n        cam.stop()\n"),
    # The zoom tool takes the press while Z is held.
    ("\tlocal function on_press(e: any)\n        cancel_wheel()\n",
     "\tlocal function on_press(e: any)\n        cancel_wheel()\n\t\tif cam.press(e) then\n\t\t\treturn\n\t\tend\n"),
    ("\tlocal function on_move(e: any)\n\t\tlocal t0 = os.clock()\n",
     "\tlocal function on_move(e: any)\n\t\tif cam.move(e) then\n\t\t\treturn\n\t\tend\n\t\tlocal t0 = os.clock()\n"),
    ("\tlocal function on_release(_e: any)\n\t\tlocal d = drag\n\t\tdrag = nil\n",
     "\tlocal function on_release(_e: any)\n\t\tif cam.release(_e) then\n\t\t\treturn\n\t\tend\n"
     "\t\tlocal d = drag\n\t\tdrag = nil\n\t\tif d and d.kind == \"pan\" and d.moved then\n\t\t\tcam.fling()\n\t\tend\n"),
    # Momentum: samples while the hand, Space or the middle button pans.
    ("\t\tif space or t == \"hand\" then\n\t\t\td.kind = \"pan\"\n",
     "\t\tif space or t == \"hand\" then\n\t\t\td.kind = \"pan\"\n\t\t\tcam.begin()\n"),
    ("\t\tif d.kind == \"pan\" then\n\t\t\tpan(mx, my)\n",
     "\t\tif d.kind == \"pan\" then\n\t\t\tpan(mx, my)\n\t\t\tcam.sample(mx, my)\n"),
    ("\t\t\tif dx ~= 0 or dy ~= 0 then\n\t\t\t\tpan(dx, dy)\n",
     "\t\t\tif dx ~= 0 or dy ~= 0 then\n\t\t\t\tpan(dx, dy)\n\t\t\t\tcam.sample(dx, dy)\n"),
    ("\t\tmid = { x = e.local_x, y = e.local_y }\n",
     "\t\tmid = { x = e.local_x, y = e.local_y }\n\t\tcam.begin()\n"),
    ("\t\tmid = nil\n\t\tcursor:set(if space or tool:peek() == \"hand\" then \"grab\" else \"default\")\n",
     "\t\tmid = nil\n\t\tif e ~= nil then\n\t\t\tcam.fling()\n\t\tend\n"
     "\t\tcursor:set(if space or tool:peek() == \"hand\" then \"grab\" else \"default\")\n"),
    # The wheel per the preferences (scroll to zoom, inverted zoom, Shift sideways).
    (("if e.ctrl or e.meta then\n\t\t\t\tlocal f = math.clamp(math.exp(-e.dy * 0.01), 0.5, 2)", "\t\ton_pinch = function(e: any): boolean"),
     "cam.on_wheel(e, wheel, pan)\n\t\t\treturn true\n\t\tend,\n"),
    # Keys: Z (zoom tool), Shift+' and Ctrl+Shift+'; Z let go; focus lost.
    ("\t\tif k.cmd and key == \"0\" then\n",
     "\t\tif cam.key(k) then\n\t\t\treturn true\n\t\tend\n\t\tif k.cmd and key == \"0\" then\n"),
    ("\t\tlocal name = if type(key) == \"table\" then key.key else key\n",
     "\t\tlocal name = if type(key) == \"table\" then key.key else key\n\t\tcam.key_up(name)\n"),
    ("\t\ton_blur = function()\n\t\t\tspace = false\n",
     "\t\ton_blur = function()\n\t\t\tspace = false\n\t\t\tcam.blur()\n"),
    # Nudges from the preferences.
    ("local step = if k.shift then 10 else 1\n",
     "local step = Cam.nudge(k.shift == true)\n"),
    # Snapping preferences and pixel rounding for moves.
    ("if not in_layout and not reparent and not e.ctrl then\n",
     "if not in_layout and not reparent and not e.ctrl and Cam.snap_objects() then\n"),
    ("local sx, sy = Model.snap_box(m, d.T, SNAP_PX / v.zoom, e.shift and dx == 0, e.shift and dy == 0)",
     "local sx, sy = Cam.snap_box(Model, m, d.T, SNAP_PX / v.zoom, e.shift and dx == 0, e.shift and dy == 0)"),
    ("guides = Model.guides_for(m, d.T, v.zoom)\n",
     "guides = Cam.guides(Model.guides_for(m, d.T, v.zoom))\n"),
    ("\t\tdx, dy = round(dx), round(dy)\n\t\td.dx, d.dy = dx, dy\n",
     "\t\tdx, dy = Cam.move_delta(dx, dy, d.union0)\n\t\td.dx, d.dy = dx, dy\n"),
    # Resizes: snapping and rounding.
    ("if up and d.T and not e.ctrl then\n",
     "if up and d.T and not e.ctrl and Cam.snap_objects() then\n"),
    ("\t\tx0, y0 = round(x0), round(y0)\n\t\tx1, y1 = math.max(x0 + 1, round(x1)), math.max(y0 + 1, round(y1))\n",
     "\t\tx0, y0 = Cam.px(x0), Cam.px(y0)\n\t\tx1, y1 = math.max(x0 + 1, Cam.px(x1)), math.max(y0 + 1, Cam.px(y1))\n"),
    ("\t\tif up and d.T then\n\t\t\tguides = Model.guides_for(nb, d.T, v.zoom)\n",
     "\t\tif up and d.T and Cam.snap_objects() and not e.ctrl then\n\t\t\tguides = Model.guides_for(nb, d.T, v.zoom)\n"),
    # Drawing: whole points for shapes, pixel centres for lines.
    ("\t\t\td.rect = { round(math.min(x0, x0 + w)), round(math.min(y0, y0 + h)), round(math.abs(w)), round(math.abs(h)) }\n"
     "\t\t\td.line = { d.px, d.py, cx, cy }\n",
     "\t\t\td.rect = Cam.draw_rect(x0, y0, w, h)\n"
     "\t\t\td.line = Cam.draw_line(d.px, d.py, cx, cy)\n"),
    ("\t\t\tlocal ax, ay, bx, by = l[1] - x, l[2] - y, l[3] - x, l[4] - y\n"
     "\t\t\tlocal node = make_node(\"line\", math.max(w, 1), math.max(h, 1))\n"
     "\t\t\tnode.geometry = `M{round(ax)} {round(ay)} L{round(bx)} {round(by)}`\n"
     "\t\t\tinsert(node, d.parent or \"\", round(x), round(y), \"Draw line\")\n",
     "\t\t\tlocal node = make_node(\"line\", math.max(w, 1), math.max(h, 1))\n"
     "\t\t\tlocal lx, ly = Cam.line_place(node, l)\n"
     "\t\t\tinsert(node, d.parent or \"\", lx, ly, \"Draw line\")\n"),
    ("insert(node, d.parent or \"\", round(x), round(y), \"Draw \" .. t,",
     "insert(node, d.parent or \"\", Cam.px(x), Cam.px(y), \"Draw \" .. t,"),
    # The pixel grid and the zoom tool over the board, under the selection marks.
    ("\t\tframe_labels(false), frame_labels(true),\n",
     "\t\tframe_labels(false), frame_labels(true),\n\t\tcam.grid_layer(function(): { any }\n\t\t\tlocal i = ix:get()\n\t\t\tlocal out = {}\n\t\t\tfor _, id in i.kids[\"\"] or {} do\n\t\t\t\tlocal n = i.by[id]\n\t\t\t\tif n and n.bounds then\n\t\t\t\t\ttable.insert(out, n.bounds)\n\t\t\t\tend\n\t\t\tend\n\t\t\treturn out\n\t\tend), cam.tool_layer(),\n"),
    # The camera API (pages: save, restore and cancel per page).
    ("\t\t\tzoom_step = zoom_step,\n",
     "\t\t\tcamera = cam.api,\n\t\t\tzoom_step = zoom_step,\n"),
    # Ctrl+Shift+- (`_`) zooms the canvas out as Ctrl+Shift+= (`+`) zooms it
    # in; else it fell through to the window's zoom (zgx zoom.rs: `_` is a
    # zoom key) and shrank the whole app while the canvas had focus.
    ("\t\tif k.cmd and key == \"-\" then\n",
     "\t\tif k.cmd and (key == \"-\" or key == \"_\") then\n"),
    # (after the first patch, which brings Cam in)
    ("local Cam: any = require(\"./cam\")\n",
     "local Cam: any = require(\"./cam\")\n\tlocal CamMath: any = require(\"./cam_math\")\n"),
    # A resize: an automatic first view the person hasn't moved fits again
    # when the Canvas shrinks, and when it grows back within the size of the
    # first sight (not past it: a transient overheight); any other view keeps its place on screen
    # (re-centring moved the board out of sight when the layout grew past a
    # clipped edge) unless objects that showed beside the panels would no
    # longer show a strip there; then it moves as little as brings one back.
    ("                local v = view:peek()\n                if v and now.w > 0 and now.h > 0 and s.w > 0 and s.h > 0 then\n"
     "                    set_view(v.x + (s.w - now.w)/2, v.y + (s.h - now.h)/2, v.zoom)\n                end\n",
     "                local v = view:peek()\n                if v and now.w > 0 and now.h > 0 and s.w > 0 and s.h > 0 then\n"
     "                    if CamMath.same_view(v, auto_view) and CamMath.refits(now, s, auto_home) then\n"
     "                        first_fit(s)\n"
     "                    else\n"
     "                        local ins = if props.insets then props.insets() else nil\n"
     "                        local nx, ny = CamMath.resized(v, now, s, root_boxes(), ins)\n"
     "                        if nx ~= v.x or ny ~= v.y then\n                            set_view(nx, ny, v.zoom)\n                        end\n"
     "                    end\n                end\n"),
    # The first sight waits for a real size and frames the board within what
    # the panels leave uncovered (the whole board under them when that's too
    # small, and then one object at least beside them); Shift+1 still fits
    # the whole board. The view it makes stays "automatic" until moved.
    ("\t-- The first sight of a Design: all of it, at most 100 %.\n\tui.effect(function()\n\t\tlocal s = size:get()\n"
     "\t\tlocal list = roots:get()\n\t\tif view:peek() or s.w <= 0 or #list == 0 then\n\t\t\treturn\n\t\tend\n\t\tfit()\n",
     "\t-- The objects' own boxes (top level and pending), for what shows beside\n"
     "\t-- the panels: the empty middle of a sparse board is not content.\n"
     "\tlocal function root_boxes(): { { number } }\n"
     "\t\tlocal i = ix:peek()\n\t\tlocal out = {}\n"
     "\t\tfor _, id in i.kids[\"\"] or {} do\n\t\t\tlocal n = i.by[id]\n\t\t\tif n and n.bounds then\n\t\t\t\ttable.insert(out, n.bounds)\n\t\t\tend\n\t\tend\n"
     "\t\tfor _, r in roots:peek() do\n\t\t\tlocal p = r.pending\n\t\t\tif p then\n\t\t\t\ttable.insert(out, { p[2], p[3], p[4], p[5] })\n\t\t\tend\n\t\tend\n"
     "\t\treturn out\n\tend\n"
     "\tlocal auto_view: any = nil\n"
     "\tlocal auto_home: any = nil\n"
     "\tlocal function first_fit(s: { w: number, h: number })\n"
     "\t\tlocal ins = if props.insets then props.insets() else nil\n"
     "\t\tlocal whole = CamMath.first_whole(s, ins)\n"
     "\t\tfit_rect(extent(), 1, whole)\n"
     "\t\tlocal v = view:peek()\n"
     "\t\tif v and whole then\n"
     "\t\t\tlocal nx, ny = CamMath.reach(v, root_boxes(), s, ins)\n"
     "\t\t\tif nx ~= v.x or ny ~= v.y then\n\t\t\t\tset_view(nx, ny, v.zoom)\n\t\t\t\tv = view:peek()\n\t\t\tend\n\t\tend\n"
     "\t\tauto_view = if v then { x = v.x, y = v.y, zoom = v.zoom } else nil\n"
     "\tend\n"
     "\t-- The first sight of a Design: all of it, at most 100 %.\n\tui.effect(function()\n\t\tlocal s = size:get()\n"
     "\t\tlocal list = roots:get()\n"
     "\t\tif view:peek() or s.w < CamMath.FIT_MIN or s.h < CamMath.FIT_MIN or #list == 0 then\n\t\t\treturn\n\t\tend\n"
     "\t\tfirst_fit(s)\n"
     "\t\tauto_home = { w = s.w, h = s.h }\n"),
]

SHELL = [
    # Zoom menu: 50 / 100 / 200 % eased like the wheel, then the canvas toggles.
    ("\t\tapi.zoom_at(z, if w > 0 then l + (w - l - r) / 2 else 600, 400)\n",
     "\t\tlocal zx = if w > 0 then l + (w - l - r) / 2 else 600\n"
     "\t\tif api.camera then\n\t\t\tapi.camera.zoom_to(z, zx, 400)\n\t\t\treturn\n\t\tend\n"
     "\t\tapi.zoom_at(z, if w > 0 then l + (w - l - r) / 2 else 600, 400)\n"),
    ("\t\tzitem(\"Zoom to 200%\", nil, function()\n\t\t\tzoom_to(2)\n\t\tend),\n",
     "\t\tzitem(\"Zoom to 200%\", nil, function()\n\t\t\tzoom_to(2)\n\t\tend),\n"
     "\t\trequire(\"./cam\").zoom_menu_rows(L),\n"),
    # Canvas settings (palette, empty-canvas menu): the properties panel opens
    # with nothing selected to show the camera preferences, as the brief does;
    # it shows only with a selection otherwise, so the section was unreachable.
    ("(brief_open:get() and source.brief ~= nil))",
     "(brief_open:get() and source.brief ~= nil) or (cam_prefs_open:get() and #(source.selection:get() or {}) == 0))"),
    ("\tlocal brief_open = ui.use_state(false)\n",
     "\tlocal brief_open = ui.use_state(false)\n\tlocal cam_prefs_open = require(\"./cam\").prefs_panel()\n"),
    ("\t\tif not props_open:get() then\n\t\t\tbrief_open:set(false)\n\t\tend\n",
     "\t\tif not props_open:get() then\n\t\t\tbrief_open:set(false)\n\t\t\tcam_prefs_open:set(false)\n\t\tend\n"
     "\tend)\n\tui.effect(function()\n\t\tif cam_prefs_open:get() and not props_open:peek() then\n\t\t\tpanel_tab:set(\"design\")\n"
     "\t\t\tprops_open:set(true)\n\t\tend\n"),
]

MODULES = ("tab/cam.luau", "tab/cam_prefs.luau", "tab/cam_math.luau", "tab/cam_glide.luau", "tab/ext/p04_camera.luau")


def apply(root, patch):
    canvas = (root / "tab/canvas.luau").read_text()
    if "require(\"./cam\")" in canvas:
        return  # already applied to this copy
    for need in MODULES:
        if not (root / need).is_file():
            raise FileNotFoundError(f"{need} missing: the overlay was not copied")
    patch(root, "tab/canvas", CANVAS)
    patch(root, "tab/shell", SHELL)
