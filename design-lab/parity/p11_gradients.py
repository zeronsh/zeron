"""Lane 11: gradients, Bézier mesh gradients and the paint clipboard.

the file format audit IDs 070, 072-075, 084. New modules live in the overlay:

  tab/mesh_paint.luau      mesh model (the format's file form), editing, tessellation, raster, PNG
  tab/mesh_draw.luau       mesh fills on the board as cached bitmaps (keeps the GPU image path)
  tab/paint_handles.luau   on-canvas handles: linear/radial/angular geometry and stops, mesh points
  tab/mesh_panel.luau      the picker's mesh section (grid, mirroring, outline, colours, point tools)
  tab/paint_clipboard.luau typed clipboard for fills, strokes and effects with token reconciliation
  tab/ext/p11_paints.luau  palette, context menu and keys for the clipboard and handles
  engine/mesh_scene.luau   scene paint and HTML export for meshes
  engine/mesh_html.luau    mesh HTML layers: scale- and content-sized deflate PNGs, no buffer, yielding
  engine/ext/p11_mesh.luau gives mesh_html the service's sleep (service extension)

This module only adds small anchored hooks to the assembled files. Every
replacement keeps its anchor text so later lanes still match.
"""
import parity_lib

MARK = "-- (lane 11)"


def _scene(root, patch):
    patch(root, "engine/scene", [
        ('\telseif v.type == "gradient" then\n\t\tlocal kind = v.gradientType',
         f'\telseif v.type == "mesh_gradient" or require("./mesh_scene").stashed(v) then {MARK} Bézier mesh\n'
         '\t\treturn require("./mesh_scene").paint(v, op, blend)\n'
         '\telseif v.type == "gradient" then\n\t\tlocal kind = v.gradientType'),
    ])
    # Keep gradient handles' geometry in the scene: the format's size can be negative
    # (a flipped ellipse); the scene's numbers already pass through.


def _draw(root, patch):
    patch(root, "tab/draw", [
        ('local function brush(p: any, it: any, m: Affine, op: number): Paint?\n',
         'local function brush(p: any, it: any, m: Affine, op: number): Paint?\n'
         f'\tif p.k == "mesh" then {MARK} where no bitmap can be drawn: its stand-in\n'
         '\t\tp = p.stand or p\n'
         '\tend\n'),
        ('\t\tif p.k == "image" then\n',
         f'\t\tif p.k == "mesh" and mesh_draw().fill(c, it, m, op, p, shape_path, canvas_bounds, MeshNodes) then {MARK}\n'
         '\t\t\tcontinue\n'
         '\t\tend\n'
         '\t\tif p.k == "image" then\n'),
        ('local Stream = require("./streaming")\n',
         'local Stream = require("./streaming")\n'
         f'local MeshDraw: any = nil {MARK} loaded with the first mesh paint drawn\n'
         'local MeshNodes: any = nil -- the list draw_root is drawing (blend backdrops)\n'
         'local function mesh_draw(): any\n'
         '\tif not MeshDraw then\n'
         '\t\tMeshDraw = require("./mesh_draw")\n'
         '\t\tMeshDraw.on_board = Motion.on_board\n'
         '\t\tMeshDraw.notify = function(mkey: string)\n'
         '\t\t\tSpeed.picture(mkey, M.listeners)\n'
         '\t\tend\n'
         '\tend\n'
         '\treturn MeshDraw\n'
         'end\n'),
        ('local function draw_stroke(c: Canvas, it: any, m: Affine, op: number)\n\tlocal s = it.stroke\n',
         'local function draw_stroke(c: Canvas, it: any, m: Affine, op: number)\n\tlocal s = it.stroke\n'
         f'\tlocal mesh_p = s.fill and s.fill[1] {MARK} a mesh stroke: the mesh through it\n'
         '\tif mesh_p and mesh_p.k == "mesh" and mesh_draw().stroke(c, it, m, op, mesh_p, s, shape_path, MeshNodes) then\n'
         '\t\treturn\n'
         '\tend\n'),
        ('\tlocal nodes = root.nodes\n\tif not nodes then\n\t\treturn\n\tend\n',
         '\tlocal nodes = root.nodes\n\tif not nodes then\n\t\treturn\n\tend\n'
         f'\tMeshNodes = nodes {MARK}\n'),
    ])
    patch(root, "tab/speed", [
        ('\t\t\t\tif type(src) == "string" and string.sub(src, 1, 4) == "img:" then\n',
         f'\t\t\t\tif type(p.mkey) == "string" then {MARK} a mesh bitmap arriving\n'
         '\t\t\t\t\tset[p.mkey] = true\n'
         '\t\t\t\tend\n'
         '\t\t\t\tif type(src) == "string" and string.sub(src, 1, 4) == "img:" then\n'),
    ])


def _design_file(root, patch):
    # Import keeps the file format mesh as a mesh (drawn faithfully) instead of a
    # two-colour linear gradient; export writes it back unchanged.
    patch(root, "engine/design_file", [
        (('\t\t\telseif p.type == "mesh_gradient" then\n', '\t\t\tend\n\t\tend\n\t\ttable.insert(out, np)'),
         '\t\t\telseif p.type == "mesh_gradient" then\n'
         f'\t\t\t\t{MARK} kept as the reference editor wrote it; the board draws its control lattice\n'
         '\t\t\t\tlocal _, why = require("../tab/mesh_paint").normalize(p)\n'
         '\t\t\t\tif why then\n'
         '\t\t\t\t\tctx.W.add("mesh", why .. "; kept but not drawn", id)\n'
         '\t\t\t\tend\n'),
    ])


def _export(root, patch):
    patch(root, "engine/export", [
        ('function M.html(doc: any, ids: { string }?, opts: any?): string\n\topts = opts or {}\n',
         'function M.html(doc: any, ids: { string }?, opts: any?): string\n\topts = opts or {}\n'
         f'\trequire("./mesh_scene").begin(opts) {MARK} mesh layers: scale and pixel budget\n'),
        ('\t\telseif p.k == "image" then\n',
         f'\t\telseif p.k == "mesh" then {MARK}\n'
         '\t\t\ttable.insert(layers, require("./mesh_scene").css(p, box))\n'
         '\t\telseif p.k == "image" then\n'),
        ('\nreturn M\n',
         f'\nM.html = require("./mesh_scene").wrap(M.html) {MARK} mesh layers drawn between two runs, yielding\nreturn M\n'),
    ])


def _props_label(root, patch):
    patch(root, "tab/props", [
        ('\t\telseif type(rp) == "table" and rp.type == "image" then\n',
         f'\t\telseif type(rp) == "table" and rp.type == "mesh_gradient" then {MARK}\n'
         '\t\t\tlocal c1 = type(rp.colors) == "table" and resolve(rp.colors[1]) or "#000000"\n'
         '\t\t\tswatch = if type(c1) == "string" then c1 else "#000000"\n'
         '\t\t\tlabel = "Mesh gradient"\n'
         '\t\telseif type(rp) == "table" and rp.type == "image" then\n'),
    ])


def _picker(root, patch):
    # The Gradient tab gains Mesh; the picker opens the board's handles for
    # the paint it edits, and copies or pastes that one paint.
    patch(root, "tab/picker", [
        ('\tclose: (() -> ())?,\n}\n\nfunction M.Picker(props: PickerProps): Node\n',
         '\tclose: (() -> ())?,\n'
         f'\ttarget: any?, {MARK} {{ ids, slot }}: the layer paint it edits (board handles, paint clipboard)\n'
         '}\n\nfunction M.Picker(props: PickerProps): Node\n'),
        ('\tlocal tab = ui.use_state(kind0)\n',
         f'\tif type(p) == "table" and p.type == "mesh_gradient" then {MARK}\n'
         '\t\tkind0 = "gradient"\n'
         '\tend\n'
         '\tlocal tab = ui.use_state(kind0)\n'),
        ('\n\tlocal function switch_tab(value: any)\n',
         f'\n\tlocal MeshPanel = require("./mesh_panel") {MARK}\n'
         '\tlocal mesh_st = MeshPanel.state(p, props)\n'
         '\tlocal function switch_tab(value: any)\n'
         '\t\tif value == "gradient" and mesh_st.mode:peek() == "mesh" then\n'
         '\t\t\ttab:set(value)\n'
         '\t\t\tprops.commit(MeshPanel.current(mesh_st, grad), false)\n'
         '\t\t\treturn\n'
         '\t\tend\n'),
        ('{ value = "angular", label = "Angular" } },\n\t\t\t\tcommit = function(v: any)\n',
         '{ value = "angular", label = "Angular" }, { value = "mesh", label = "Mesh" } },\n'
         '\t\t\t\tcommit = function(v: any)\n'
         f'\t\t\t\t\tif v == "mesh" then {MARK}\n'
         '\t\t\t\t\t\tMeshPanel.to_mesh(mesh_st, props)\n'
         '\t\t\t\t\t\treturn\n'
         '\t\t\t\t\tend\n'),
        ('\tlocal function image_editor(): Node\n',
         f'\tlocal plain_gradient_editor = gradient_editor {MARK} Mesh, or the types above\n'
         '\tgradient_editor = function(): Node\n'
         '\t\treturn MeshPanel.editor({ L = L, props = props, st = mesh_st, grad = grad, linear = plain_gradient_editor, seg = seg, square_btn = square_btn, sub_title = sub_title })\n'
         '\tend\n'
         '\n'
         '\tlocal function image_editor(): Node\n'),
        ('\t\t\tif props.close\n\t\t\t\tthen square_btn(L, {\n\t\t\t\t\tid = "picker-close",\n',
         f'\t\t\tMeshPanel.clip_buttons(L, props, square_btn), {MARK}\n'
         '\t\t\tif props.close\n\t\t\t\tthen square_btn(L, {\n\t\t\t\t\tid = "picker-close",\n'),
    ])
    patch(root, "tab/props", [
        ('\t\t\t\t\t\tpaint = p,\n\t\t\t\t\t\tresolve = resolve,\n\t\t\t\t\t\ttokens = color_tokens,\n',
         '\t\t\t\t\t\tpaint = p,\n\t\t\t\t\t\tresolve = resolve,\n\t\t\t\t\t\ttokens = color_tokens,\n'
         f'\t\t\t\t\t\ttarget = if o.solid_only then nil else {{ ids = ids_l, slot = o.id }}, {MARK}\n'),
    ])


def _canvas(root, patch):
    # Presses on the open paint's handles drag them instead of selecting;
    # the handles draw over the selection's marks.
    patch(root, "tab/canvas", [
        ('    ui.on_cleanup(Stream.watch(roots,view,size))\n',
         '    ui.on_cleanup(Stream.watch(roots,view,size))\n'
         f'\tui.on_cleanup(require("./mesh_draw").watch(view)) {MARK} mesh bitmaps at this zoom\n'),
        ('local Noodles = require("./noodles")\n',
         'local Noodles = require("./noodles")\n'
         f'local PaintHandles = require("./paint_handles") {MARK}\n'),
        ("\t\t-- (D2) a press elsewhere lets a drawn text's wait for its editor go\n\t\tawaiting = nil\n",
         "\t\t-- (D2) a press elsewhere lets a drawn text's wait for its editor go\n\t\tawaiting = nil\n"
         f'\t\tif tool:peek() == "move" and not space and not editing:peek() and PaintHandles.press(ix:peek(), v, e.local_x, e.local_y, e.shift == true) then {MARK}\n'
         '\t\t\tdrag = ({ kind = "paint" } :: any)\n'
         '\t\t\tlocal el_ph = surface:peek()\n'
         '\t\t\tif el_ph then\n'
         '\t\t\t\tel_ph:focus()\n'
         '\t\t\tend\n'
         '\t\t\treturn\n'
         '\t\tend\n'),
        ('\t\tlocal d = drag\n\t\tif not d then\n\t\t\tif editing:peek() then\n\t\t\t\treturn\n\t\t\tend\n',
         f'\t\tif drag and (drag :: any).kind == "paint" then {MARK}\n'
         '\t\t\tPaintHandles.move(ix:peek(), v, e.local_x, e.local_y, ui.modifiers.control:peek() or ui.modifiers.meta:peek())\n'
         '\t\t\treturn\n'
         '\t\tend\n'
         '\t\tlocal d = drag\n\t\tif not d then\n\t\t\tif editing:peek() then\n\t\t\t\treturn\n\t\t\tend\n'
         '\t\t\tlocal ph_cursor = if tool:peek() == "move" and not space then PaintHandles.hover(ix:peek(), v, e.local_x, e.local_y) else nil\n'
         '\t\t\tif ph_cursor then\n'
         '\t\t\t\tcursor:set(ph_cursor)\n'
         '\t\t\t\tif hover:peek() ~= nil then\n'
         '\t\t\t\t\thover:set(nil)\n'
         '\t\t\t\tend\n'
         '\t\t\t\treturn\n'
         '\t\t\tend\n'),
        # (01 integration) the function line only, so the camera lane's release
        # hook may sit before or after this one.
        ('\tlocal function on_release(_e: any)\n',
         '\tlocal function on_release(_e: any)\n'
         f'\t\tif drag and (drag :: any).kind == "paint" then {MARK}\n'
         '\t\t\tdrag = nil\n'
         '\t\t\tPaintHandles.release()\n'
         '\t\t\treturn\n'
         '\t\tend\n'),
        ('\t\t\tpointer_events = "none",\n\t\t\tdraw = draw_overlay,\n\t\t},\n',
         '\t\t\tpointer_events = "none",\n\t\t\tdraw = draw_overlay,\n\t\t},\n'
         f'\t\tPaintHandles.layer(tab_id, view, ix, look), {MARK} gradient and mesh handles\n'),
    ])


def apply(root, patch):
    if parity_lib.has(root, "engine/scene.luau", MARK):
        return  # already applied to this copy
    for need in ("tab/mesh_paint.luau", "tab/mesh_draw.luau", "tab/paint_handles.luau", "tab/mesh_panel.luau",
                 "tab/paint_clipboard.luau", "tab/ext/p11_paints.luau", "engine/mesh_scene.luau",
                 "engine/mesh_html.luau", "engine/ext/p11_mesh.luau"):
        if not (root / need).is_file():
            raise FileNotFoundError(f"{need} missing: the overlay was not copied")
    _scene(root, patch)
    _draw(root, patch)
    _design_file(root, patch)
    _export(root, patch)
    _props_label(root, patch)
    _picker(root, patch)
    _canvas(root, patch)
