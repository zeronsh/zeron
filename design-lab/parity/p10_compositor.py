"""Lane 10 Compositor: one compositing model for every Design Lab output.

Hooks tab/fx.luau (overlay) into tab/draw.luau, the path the editor, Play,
thumbnails, PNG/PDF/ZIP export and agent screenshots share, so they draw
the format's ordered effect stack (background blur, drop shadows knocked out under
translucent silhouettes, inner shadows, layer blur), blend modes per paint
and per shadow, group opacity isolation and sibling masks. Maps the same
model to CSS in the HTML exporter through engine/composite.luau, and lets the
scene, the agent API and the file format converter carry `mask` and the format's blend
aliases. Contract: reports/render.md.
"""
import parity_lib

DRAW = [
    # The compositor, bound once draw.luau has defined its helpers.
    ('local Motion = require("./motion")',
     'local Motion = require("./motion")\nlocal Fx = require("./fx")'),
    (("local function draw_shadows(c: Canvas, it: any, m: Affine, op: number)", "-- `skip_gif`: GIF paints left out"),
     "local function draw_shadows(c: Canvas, it: any, m: Affine, op: number, i: number?)\n"
     "\t-- (lane 10: background blur and drop shadows in the format's order, tab/fx.luau)\n"
     "\tFx.under(c, it, m, op, i)\nend\n\n"),
    # (after `local s`, so the function head and its first line stay one
    # anchor for other lanes: lane 11 puts its mesh stroke there, ahead of this)
    ("local function draw_stroke(c: Canvas, it: any, m: Affine, op: number)\n\tlocal s = it.stroke\n",
     "local function draw_stroke(c: Canvas, it: any, m: Affine, op: number)\n\tlocal s = it.stroke\n"
     "\tif Fx.stroke(c, it, m, op) then\n\t\treturn\n\tend\n"),
    ("\tlocal nodes = root.nodes\n\tif not nodes then\n\t\treturn\n\tend\n",
     "\tlocal nodes = root.nodes\n\tif not nodes then\n\t\treturn\n\tend\n\tFx.begin(root)\n"),
    ("\t\t\tlocal my_op = op * (it.op or 1)\n",
     # (a native layer takes the group's opacity: its content draws at `op`)
     "\t\t\tlocal my_op = Fx.open(c, it, m, i, op)\n\t\t\tlocal fx_skip = Fx.enter(c, it, m, i)\n"),
    ("\t\t\tif under then\n", "\t\t\tif under or fx_skip then\n"),
    ("draw_shadows(c, it, m, my_op)", "draw_shadows(c, it, m, my_op, i)"),
    ("\t\t\t\tif it.fill and it.t ~= \"text\" then\n\t\t\t\t\tdraw_fill(c, it, m, my_op, gifs ~= nil and gifs[it.id] == true)\n\t\t\t\tend\n",
     "\t\t\t\tif it.fill and it.t ~= \"text\" and not Fx.fill(c, it, m, my_op, i, gifs ~= nil and gifs[it.id] == true) then\n"
     "\t\t\t\t\tdraw_fill(c, it, m, my_op, gifs ~= nil and gifs[it.id] == true)\n\t\t\t\tend\n"),
    ("\t\t\t\telseif it.icon then\n\t\t\t\t\tdraw_icon(c, it, m, my_op)\n\t\t\t\tend\n",
     "\t\t\t\telseif it.icon then\n\t\t\t\t\tdraw_icon(c, it, m, my_op)\n\t\t\t\tend\n\t\t\t\tFx.over(c, it, m, my_op, i)\n"),
    ("\t\t\telseif it.stroke then\n\t\t\t\tdraw_stroke(c, it, m, my_op)\n\t\t\tend\n",
     "\t\t\telseif it.stroke then\n\t\t\t\tdraw_stroke(c, it, m, my_op)\n\t\t\tend\n"
     "\t\t\tif n == 0 then\n\t\t\t\tFx.leave(c, it)\n\t\t\tend\n"),
    ("\t\t\tlocal top = table.remove(stack) :: any\n\t\t\tif top.clip then\n",
     "\t\t\tlocal top = table.remove(stack) :: any\n\t\t\tFx.close_in(c, top.it)\n\t\t\tif top.clip then\n"),
    ("\t\t\t\tdraw_stroke(c, top.it, top.m, op * (top.it.op or 1))\n\t\t\tend\n",
     "\t\t\t\tdraw_stroke(c, top.it, top.m, Fx.stroke_op(top.it, op))\n\t\t\tend\n\t\t\tFx.leave(c, top.it)\n"),
    ("\t\tlocal top = table.remove(stack) :: any\n\t\tif top.clip then\n",
     "\t\tlocal top = table.remove(stack) :: any\n\t\tFx.close_in(c, top.it)\n\t\tif top.clip then\n"),
    ("\t\t\tdraw_stroke(c, top.it, top.m, top.op * (top.it.op or 1))\n\t\tend\n\tend\n",
     "\t\t\tdraw_stroke(c, top.it, top.m, Fx.stroke_op(top.it, top.op))\n\t\tend\n\t\tFx.leave(c, top.it)\n\tend\n\tFx.finish(c)\n"),
]

DRAW_TAIL = """
-- (lane 10) the helpers tab/fx.luau draws with
M.outline_cmds = outline_cmds
M.path_of = path_of
M.brush = brush
M.draw_fill = draw_fill
M.fx = Fx
Fx.bind(M)

return M
"""

SCENE = [
    # the format's spellings (`light`, `linearBurn`) are kept and drawn as the reference editor draws them.
    ("\thue = true, saturation = true, color = true, luminosity = true,\n}",
     "\thue = true, saturation = true, color = true, luminosity = true,\n"
     "\tlight = true, linearBurn = true, plus = true,\n}"),
    ("\t\t\titem.fx = effects(node.effect)\n\t\tend\n",
     "\t\t\titem.fx = effects(node.effect)\n\t\tend\n"
     "\t\t-- (lane 10) a shape that clips the siblings after it\n"
     "\t\tif sh and node.mask == true and t ~= \"frame\" then\n\t\t\titem.mask = true\n\t\tend\n"),
    ("\t\tlocal at = #out\n\t\tfor _, c in (node.children or {}) do\n\t\t\tvisit(c, node, depth + 1, m, b)\n\t\tend\n",
     "\t\tlocal at = #out\n\t\tlocal masked_by: any = nil\n\t\tfor _, c in (node.children or {}) do\n"
     "\t\t\tlocal first = #out + 1\n\t\t\tvisit(c, node, depth + 1, m, b)\n"
     "\t\t\tlocal made = out[first]\n"
     "\t\t\tif made and made.p == node.id then\n"
     "\t\t\t\tif masked_by and not made.mask then\n"
     "\t\t\t\t\tmade.mk = masked_by.id\n"
     "\t\t\t\t\tmade.mclip = { box = masked_by.box, shape = masked_by.shape }\n"
     "\t\t\t\tend\n"
     "\t\t\t\tif made.mask then\n\t\t\t\t\tmasked_by = made\n\t\t\t\tend\n"
     "\t\t\tend\n\t\tend\n"),
]

EXPORT = [
    ('local Vars = require("./vars")', 'local Vars = require("./vars")\nlocal Composite = require("./composite")'),
    # Shadows in the format's order (CSS lists the topmost first); a frame without
    # its own paint casts them from its contents (filter: drop-shadow).
    ("\t\tfor _, e in (item.fx or {}) do\n\t\t\tif e.k == \"shadow\" then\n"
     "\t\t\t\ttable.insert(shadows, (if e.inner then \"inset \" else \"\") .. `{px(e.x)} {px(e.y)} {px(e.blur)} {px(e.spread)} {css_color(e.color)}`)\n"
     "\t\t\tend\n\t\tend\n",
     "\t\tif not ((item.n or 0) > 0 and not (item.fill and #item.fill > 0)) then\n"
     "\t\t\tlocal fx_shadow = Composite.box_shadow(item.fx)\n"
     "\t\t\tif fx_shadow then\n\t\t\t\ttable.insert(shadows, fx_shadow)\n\t\t\tend\n\t\tend\n"),
    (("\tlocal filters = {}\n\tfor _, e in (item.fx or {}) do\n", "\tif Resolve.reference(w.opacity) then"),
     "\tlocal filters = {}\n"
     "\tlocal fx_stack = Composite.stack(item.fx)\n"
     "\tif tag == \"svg\" or ((item.n or 0) > 0 and not (item.fill and #item.fill > 0)) then\n"
     "\t\tfor _, f in Composite.drop_filter(item.fx) do\n\t\t\ttable.insert(filters, f)\n\t\tend\n\tend\n"
     "\tif fx_stack.blur then\n\t\ttable.insert(filters, `blur({px(fx_stack.blur / 2)})`)\n\tend\n"
     "\tif #filters > 0 then\n\t\tset(\"filter\", table.concat(filters, \" \"))\n\tend\n"
     "\tfor _, kv in Composite.css(item, false) do\n"
     "\t\tif kv[1] ~= \"filter\" and kv[1] ~= \"box-shadow\" then\n\t\t\tset(kv[1], kv[2])\n\t\tend\n\tend\n"),
    ("\tfor _, e in (fx or {}) do\n\t\tif e.k == \"shadow\" then\n"
     "\t\t\ttable.insert(shadows, (if e.inner then \"inset \" else \"\") .. `{px(e.x)} {px(e.y)} {px(e.blur)} {px(e.spread)} {css_color(e.color)}`)\n"
     "\t\tend\n\tend\n",
     "\tlocal fx_shadow = Composite.box_shadow(fx)\n\tif fx_shadow then\n\t\ttable.insert(shadows, fx_shadow)\n\tend\n"),
]


def apply(root, patch):
    if parity_lib.has(root, "tab/draw.luau", 'local Fx = require("./fx")'):
        raise ValueError("p10: draw.luau already has the compositor")
    for rel in ("tab/fx.luau", "engine/composite.luau"):
        if not (root / rel).is_file():
            raise FileNotFoundError(f"p10: overlay module {rel} missing")
    patch(root, "tab/draw", DRAW)
    parity_lib.patch_text(root, "tab/draw.luau", [("\nreturn M\n", DRAW_TAIL)])
    patch(root, "engine/scene", SCENE)
    patch(root, "engine/export", EXPORT)
    # The Lab's own key for masks: agents may set it, the reference editor keeps it in metadata.vu.
    # (01 integration) without the line head: lane 02 puts page = true first
    patch(root, "engine/edit", [("type = true, locked = true, inProgressBy = true,",
                                 "type = true, mask = true, locked = true, inProgressBy = true,")])
    patch(root, "engine/design_file", [("local VU_ONLY = { interactions = true,",
                                "local VU_ONLY = { mask = true, interactions = true,")])
    patch(root, "engine/guide_text", [
        ("`blendMode` is `normal`, `darken`, `multiply`, `colorBurn`, `lighten`, `screen`, `colorDodge`, `linearDodge`, `overlay`, `softLight`, `hardLight`, `difference`, `exclusion`, `hue`, `saturation`, `color` or `luminosity`.",
         "`blendMode` is `normal`, `darken`, `multiply`, `colorBurn`, `lighten`, `screen`, `colorDodge`, `linearDodge`, `overlay`, `softLight`, `hardLight`, `difference`, `exclusion`, `hue`, `saturation`, `color` or `luminosity` "
         "(the format's `light` and `linearBurn` draw as lighten and multiply). Shadows take `blendMode` too. "
         "Effects draw in the format's order: background blur, drop shadows, fills, inner shadows, children, stroke. "
         "`mask = true` on a rectangle, ellipse, polygon or path clips the siblings after it in the same parent and hides the mask itself.")])
