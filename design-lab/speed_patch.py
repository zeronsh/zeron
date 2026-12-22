"""Less script work per board frame: wires overlay/tab/speed.luau into Vu's canvas.

Run on the integrated Luau (after the other patches, before the id rename):
``integrate(root, patch)`` with build.py's ``patch``. Each change leaves what is
drawn as it was; ``tests/speed_test.py`` checks that on the local the file format corpus.

- draw: the corner box without four tables a call; outline and icon paths kept
  with the numbers they were built from; bursts of fonts and decoded pictures
  redrawn once.
- canvas: the overlay's in-progress scan once per index, not at every pan.
- model: a root's index part kept by its nodes, so a redraw that copies the
  root (a font, a picture) doesn't index the whole Design again.
- service_source: whether a root shows a picture, from a set kept per root.
"""

DRAW = [
    ("local M = {}\n", 'local M = {}\nlocal Speed = require("./speed")\nM.speed = Speed\n'),
    ("local function canvas_bounds(it: any, m: Affine): (number, number, number, number)\n"
     "\tlocal w, h = it.box.w, it.box.h\n\tlocal x0, y0 = math.huge, math.huge\n"
     "\tlocal x1, y1 = -math.huge, -math.huge\n"
     "\tfor _, p in { { 0, 0 }, { w, 0 }, { w, h }, { 0, h } } do\n"
     "\t\tlocal x, y = apply(m, p[1], p[2])\n"
     "\t\tx0, y0, x1, y1 = math.min(x0, x), math.min(y0, y), math.max(x1, x), math.max(y1, y)\n"
     "\tend\n\treturn x0, y0, x1 - x0, y1 - y0\nend\n",
     "local canvas_bounds = Speed.bounds\n"),
    ("\tlocal cmds = outline_cmds(it, out)\n\tif not cmds then\n\t\treturn nil\n\tend\n\treturn path_of(cmds, m)\n",
     "\treturn Speed.outline(it, m, out, outline_cmds, path_of)\n"),
    ('\tfor _, part in ic.parts do\n\t\tlocal path = path_of(parse_svg(part.d or ""), f)',
     "\tfor k, part in ic.parts do\n\t\tlocal path = Speed.icon(ic, k, part, f, path_of, parse_svg)"),
    ("\t\t\tlocal m = M.local_map(it)\n", "\t\t\tlocal m = Speed.map(it, M.local_map)\n"),
    ("\tc:text(t.s, x, y, {\n\t\ttransform = transform,\n\t\tfont = t.font,\n\t\tsize = t.size or 14,\n"
     "\t\tweight = t.weight,\n\t\titalic = t.italic,\n\t\tcolor = color,\n\t\tline_height = t.lh,\n"
     "\t\tletter_spacing = if t.ls and t.ls ~= 0 then t.ls else nil,\n\t\twidth = t.wrap,\n"
     "\t\talign = za,\n\t\tbaseline = \"top\",\n\t})\n",
     "\tc:text(t.s, x, y, Speed.text_opts(t, color, za, transform))\n"),
    ("for _, l in M.listeners do\n\t\t\t\t\tl(key)\n\t\t\t\tend", "Speed.picture(key, M.listeners)"),
    ("function M.redraw_all()\n\tfor _, f in M.redrawers do\n\t\tf()\n\tend\nend",
     "function M.redraw_all()\n\tSpeed.redraw_all(M.redrawers)\nend"),
]

CANVAS = [
    ("for _, id in i.order do\n\t\t\tlocal n = i.by[id]\n\t\t\tif n.it.wip then",
     "for _, id in Draw.speed.wip_ids(i) do\n\t\t\tlocal n = i.by[id]\n\t\t\tif n.it.wip then"),
]

MODEL = [
    ("local part = if cache then cache[root] else nil",
     "local key = root.nodes or root\n\t\tlocal part = if cache then cache[key] else nil"),
    ("cache[root] = part", "cache[key] = part"),
]

SOURCE = [
    ("\t\t\t\tlocal shows = false\n\t\t\t\tfor _, it in r.nodes do\n\t\t\t\t\tfor _, p in it.fill or {} do\n"
     "\t\t\t\t\t\tif p.src == \"img:\" .. key then\n\t\t\t\t\t\t\tshows = true\n\t\t\t\t\t\tend\n"
     "\t\t\t\t\tend\n\t\t\t\tend\n",
     "\t\t\t\tlocal shows = Draw.speed.shows(r.nodes, key)\n"),
]


EDITS = {"tab/draw": DRAW, "tab/canvas": CANVAS, "tab/model": MODEL, "tab/service_source": SOURCE}


def integrate(root, patch):
    if not (root / "tab/speed.luau").is_file():
        raise ValueError("tab/speed.luau missing: copy design-lab/overlay first")
    for path, edits in EDITS.items():
        patch(root, path, edits)
