"""Fast, full-detail Play smart transitions (tab/play, unpatched Vu).

integrate(root, patch) with build.py's patch(root, path, replacements).

Replaces Vu's coarse redraw plate (res down to 0.35, scaled up) with:
  * device resolution within the existing 4 MP / 4096 px safety budget;
  * the redraw canvas cut to the viewport: pixels nobody sees are never
    rastered, which bounds a big plate's cost without lowering resolution;
  * redraws only when the look changes by at least half a physical pixel or
    one 8-bit colour step; between them the last raster is moved on the GPU
    (element x/y, snapped to physical pixels), so spring tails and pure moves
    cost no raster per tick. First and last frames are always exact.
"""

PATH = "tab/play"

RES_START = "-- (a big plate redraws"
RES_END = (
    "spec.res = res"  # kept: patch() replaces up to, not including, the end anchor
)

RES_NEW = """-- (design-lab play_fast: device resolution; the plate is cut
				-- to the viewport instead, pixels off screen are never rastered)
				if box.w and box.h and z > 0 then
					local vx0, vy0, vx1, vy1 = -mv.pad, -mv.pad, box.w / z + mv.pad, box.h / z + mv.pad
					local ux0, uy0 = math.max(U.x, vx0), math.max(U.y, vy0)
					local ux1, uy1 = math.min(U.x + U.w, vx1), math.min(U.y + U.h, vy1)
					if ux1 > ux0 and uy1 > uy0 then
						spec.cropped = ux0 > U.x or uy0 > U.y or ux1 < U.x + U.w or uy1 < U.y + U.h
						U.x, U.y, U.w, U.h = ux0, uy0, ux1 - ux0, uy1 - uy0
					end
				end
				spec.dpx = z * dev.scale
				do
					local ia, ib = src_n[mv.si], dst_n[mv.di]
					spec.deform = not (ia and ib and ia.rot == ib.rot and ia.shape == ib.shape)
					spec.look = not (ia and ib and ia.fill == ib.fill and ia.stroke == ib.stroke and ia.fx == ib.fx)
				end
				local density = z * dev.scale
				local area = U.w * U.h * density * density
				local longest = math.max(U.w, U.h) * density
				local res = math.min(1, math.sqrt(4000000 / math.max(1, area)), 4096 / math.max(1, longest))
				"""

APPLY_OLD = """					spec.p = p
					spec.op = op
					if spec.prog then
						spec.prog:set(p)
					end
					for _, cv in spec.canvases do"""

APPLY_NEW = """					spec.p = p
					spec.op = op
					-- (design-lab play_fast: a raster only when the look moves by
					-- half a physical pixel or a colour step; else the last one moves)
					local d = spec.drawn
					local need = d == nil or q <= 0 or q >= 1 or math.abs(op - d.op) * 255 >= 1
					if not need then
						local tol = 0.5 / (spec.dpx or z)
						need = (spec.deform and p ~= d.p) or (spec.cropped and (r.x ~= d.r.x or r.y ~= d.r.y)) or math.abs(r.w - d.r.w) >= tol or math.abs(r.h - d.r.h) >= tol
							or (spec.look and math.abs(p - d.p) >= 1 / 255)
					end
					local sx, sy = 0, 0
					if need then
						spec.drawn = { r = { x = r.x, y = r.y, w = r.w, h = r.h }, op = op, p = p }
						if spec.prog then
							spec.prog:set(p)
						end
					else
						local dpx = spec.dpx or z
						sx = math.round((r.x - d.r.x) * dpx) / dpx
						sy = math.round((r.y - d.r.y) * dpx) / dpx
					end
					for _, cv in spec.canvases do"""

EL_OLD = "anime.utils.set(cv.el, { x = spec.U.x * z, y = spec.U.y * z, scale = 1 / (cv.res or spec.res or 1), opacity = 1 })"
EL_NEW = "anime.utils.set(cv.el, { x = (spec.U.x + sx) * z, y = (spec.U.y + sy) * z, scale = 1 / (cv.res or spec.res or 1), opacity = 1 })"


def integrate(root, patch):
    text = (root / (PATH + ".luau")).read_text()
    if "design-lab play_fast" in text:
        raise ValueError("tab/play: play_fast already applied")
    patch(
        root,
        PATH,
        [
            ((RES_START, RES_END), RES_NEW),
            (APPLY_OLD, APPLY_NEW),
            (EL_OLD, EL_NEW),
        ],
    )


def suspend_editor(root, patch):
    """Keep editor state but take its heavy paint stack out of fullscreen Play."""
    shell = "\t\tCanvas {\n\t\t\tsource = source,"
    patch(root, "tab/shell", [(shell, shell + "\n\t\t\tplaying = playing,")])
    board = '        (if ui.shader and ui.layer_shader then require("./gpu").board else ui.canvas)({'
    patch(
        root,
        "tab/canvas",
        [
            (
                "return function(props: { source: Source,",
                "return function(props: { playing: any?, source: Source,",
            ),
            (
                "Motion.attach({ roots = roots,",
                "Motion.attach({ playing = props.playing, roots = roots,",
            ),
            (
                board,
                "        ui.show(function() return not props.playing or props.playing:get() == nil end,\n"
                + board,
            ),
            (
                "},roots,nativePaints, (source :: any).did),",
                "},roots,nativePaints, (source :: any).did)),",
            ),
        ],
    )
