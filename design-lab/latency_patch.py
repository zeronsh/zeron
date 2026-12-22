"""Shorter input latency on the Design Lab board (tab/model.luau, tab/canvas.luau).

Run on the integrated Luau after speed_patch, before the id rename:
``integrate(root, patch)`` with build.py's ``patch``. Nothing here skips a
pointer move or holds back an update. Each change computes the same result
with less work. ``tests/latency_test.py`` checks that on the local the file format corpus
and times both versions.

- model, the index after an edit: the board's index (hit testing, selection,
  snapping) was rebuilt over every node of every root whenever a root
  changed: every edit answer, every typed character's answer, a decoded
  picture or a font. ``Model.index_from`` reuses the previous index and
  replaces only the roots whose nodes changed. It falls back to the full
  build whenever ids or parents collide across roots, or when more than a
  quarter of the roots changed. The result has the same nodes, children
  lists and order.
- model, snapping during a move or resize: the edges and centres of every
  sibling (or every nearby Screen) were rebuilt and copied at each pointer
  move. They are now made once per drag, because a drag's targets are fixed.
  Lines are checked in the same order, so the snaps and guides are the same.
- canvas, rotate: a rotate drew its whole Screen again at each pointer move.
  It now lifts the layer like a resize (D6): the Screen is drawn once without
  it, then only the turning layer is drawn each move, under its clipping
  ancestors. The pixels end up where they did. As with a resize, the layer
  is drawn over its later siblings until the drop.
"""

MARK = "-- (design-lab latency) "

MODEL_TAIL = '''
''' + MARK + '''------------------------------------------------------------
-- A drag's snap targets are fixed while it goes on: their edges and centres
-- are made once per Targets, in the order snap_box and guides_for read them.
local snap_cache: any = setmetatable({}, { __mode = "k" })
local function snap_lines(t: Targets): any
\tlocal c = snap_cache[t]
\tif c then
\t\treturn c
\tend
\tlocal all = table.clone(t.boxes)
\tif t.parent then
\t\ttable.insert(all, t.parent)
\tend
\tlocal lx, ly = {}, {}
\tfor _, b in all do
\t\tfor _, v in xs_of(b) do
\t\t\ttable.insert(lx, v)
\t\tend
\t\tfor _, v in ys_of(b) do
\t\t\ttable.insert(ly, v)
\t\tend
\tend
\tlocal flipped = {}
\tfor _, b in t.boxes do
\t\ttable.insert(flipped, flip(b))
\tend
\tc = { all = all, lx = lx, ly = ly, flipped = flipped }
\tsnap_cache[t] = c
\treturn c
end
-- Every box's edge and centre lines (parent last), read only.
M.snap_lines = function(t: Targets): ({ number }, { number })
\tlocal c = snap_lines(t)
\treturn c.lx, c.ly
end

-- snap1 over `a` then `b` for each value: snap1(vals, a ++ b) without the copy.
local function snap2(vals: { number }, a: { number }, b: { number }, thr: number): number?
\tlocal best: number? = nil
\tfor _, v in vals do
\t\tfor _, l in a do
\t\t\tlocal d = l - v
\t\t\tif math.abs(d) <= thr and (best == nil or math.abs(d) < math.abs(best :: number) - 1e-6) then
\t\t\t\tbest = d
\t\t\tend
\t\tend
\t\tfor _, l in b do
\t\t\tlocal d = l - v
\t\t\tif math.abs(d) <= thr and (best == nil or math.abs(d) < math.abs(best :: number) - 1e-6) then
\t\t\t\tbest = d
\t\t\tend
\t\tend
\tend
\treturn best
end

M.snap_box = function(m: { number }, t: Targets, thr: number, no_x: boolean?, no_y: boolean?): (number, number)
\tlocal c = snap_lines(t)
\tlocal vx, vy = xs_of(m), ys_of(m)
\tlocal dx = if no_x then nil else snap2(vx, c.lx, spacing(m, t.boxes), thr)
\tlocal dy = if no_y then nil else snap2(vy, c.ly, spacing(flip(m), c.flipped), thr)
\treturn dx or 0, dy or 0
end

M.guides_for = function(m: { number }, t: Targets, zoom: number): Guides
\tlocal c = snap_lines(t)
\tlocal all, lx, ly = c.all, c.lx, c.ly
\tlocal eps = 0.5 / math.max(zoom, 1)
\tlocal lines, gaps = {}, {}
\tlocal abs = math.abs
\tfor _, v in xs_of(m) do
\t\tlocal y0: number, y1: number = m[2], m[2] + m[4]
\t\tlocal hit = false
\t\tfor j, b in all do
\t\t\tlocal k = 3 * j
\t\t\tif abs(lx[k - 2] - v) < eps or abs(lx[k - 1] - v) < eps or abs(lx[k] - v) < eps then
\t\t\t\thit = true
\t\t\t\ty0, y1 = math.min(y0, b[2]), math.max(y1, b[2] + b[4])
\t\t\tend
\t\tend
\t\tif hit then
\t\t\ttable.insert(lines, { v, y0, v, y1 })
\t\tend
\tend
\tfor _, v in ys_of(m) do
\t\tlocal x0: number, x1: number = m[1], m[1] + m[3]
\t\tlocal hit = false
\t\tfor j, b in all do
\t\t\tlocal k = 3 * j
\t\t\tif abs(ly[k - 2] - v) < eps or abs(ly[k - 1] - v) < eps or abs(ly[k] - v) < eps then
\t\t\t\thit = true
\t\t\t\tx0, x1 = math.min(x0, b[1]), math.max(x1, b[1] + b[3])
\t\t\tend
\t\tend
\t\tif hit then
\t\t\ttable.insert(lines, { x0, v, x1, v })
\t\tend
\tend
\tlocal function nearest(list: { { number } }, f: ({ number }) -> number): { number }?
\t\tlocal best, bd = nil, math.huge
\t\tfor _, b in list do
\t\t\tlocal d = f(b)
\t\t\tif d >= -eps and d < bd then
\t\t\t\tbest, bd = b, d
\t\t\tend
\t\tend
\t\treturn best
\tend
\tlocal row, col = {}, {}
\tfor _, b in t.boxes do
\t\tif b[2] < m[2] + m[4] and b[2] + b[4] > m[2] then
\t\t\ttable.insert(row, b)
\t\tend
\t\tif b[1] < m[1] + m[3] and b[1] + b[3] > m[1] then
\t\t\ttable.insert(col, b)
\t\tend
\tend
\tlocal function cy(b: { number }): number
\t\treturn (math.max(m[2], b[2]) + math.min(m[2] + m[4], b[2] + b[4])) / 2
\tend
\tlocal function cx(b: { number }): number
\t\treturn (math.max(m[1], b[1]) + math.min(m[1] + m[3], b[1] + b[3])) / 2
\tend
\tlocal l = nearest(row, function(b)
\t\treturn m[1] - (b[1] + b[3])
\tend)
\tlocal r = nearest(row, function(b)
\t\treturn b[1] - (m[1] + m[3])
\tend)
\tlocal u = nearest(col, function(b)
\t\treturn m[2] - (b[2] + b[4])
\tend)
\tlocal d = nearest(col, function(b)
\t\treturn b[2] - (m[2] + m[4])
\tend)
\tif l and r and math.abs((m[1] - (l[1] + l[3])) - (r[1] - (m[1] + m[3]))) < eps then
\t\ttable.insert(gaps, { l[1] + l[3], cy(l), m[1], cy(l) })
\t\ttable.insert(gaps, { m[1] + m[3], cy(r), r[1], cy(r) })
\tend
\tif u and d and math.abs((m[2] - (u[2] + u[4])) - (d[2] - (m[2] + m[4]))) < eps then
\t\ttable.insert(gaps, { cx(u), u[2] + u[4], cx(u), m[2] })
\t\ttable.insert(gaps, { cx(d), m[2] + m[4], cx(d), d[2] })
\tend
\treturn { lines = lines, gaps = gaps }
end

''' + MARK + '''the index after an edit --------------------------------
-- `kept` = { ix, keys, parts, n, clean }: an index and the root parts it was
-- built from (a part is keyed by its root's nodes, as M.index keys them).
-- An edit rewrites a root or two: the rest is taken from the last index.
-- `clean`: no id or parent appears in two roots (then the full build's
-- merging of lists never happened, and a root's part can be swapped).
local part_ids: any = setmetatable({}, { __mode = "k" })
local function ids_of(part: any): { string }
\tlocal l = part_ids[part]
\tif not l then
\t\tl = table.create(#part.list)
\t\tfor i, n in part.list do
\t\t\tl[i] = n.id
\t\tend
\t\tpart_ids[part] = l
\tend
\treturn l
end

local function kept_full(roots: { any }, cache: any): any
\tlocal ix = M.index(roots, cache)
\tif not cache then
\t\treturn { ix = ix, clean = false, full = true }
\tend
\tlocal keys, parts = {}, {}
\tlocal n, kid_keys = 0, 0
\tfor ri, root in roots do
\t\tlocal key = root.nodes or root
\t\tlocal p = cache[key]
\t\tif not p then
\t\t\t-- (an index keyed otherwise: always the full build)
\t\t\treturn { ix = ix, clean = false, full = true }
\t\tend
\t\tkeys[ri], parts[ri] = key, p
\t\tn += #p.list
\t\tfor parent in p.kids do
\t\t\tif parent ~= "" then
\t\t\t\tkid_keys += 1
\t\t\tend
\t\tend
\tend
\tlocal merged, ids = 0, 0
\tfor parent in ix.kids do
\t\tif parent ~= "" then
\t\t\tmerged += 1
\t\tend
\tend
\tfor _ in ix.by do
\t\tids += 1
\tend
\treturn { ix = ix, keys = keys, parts = parts, clean = ids == n and merged == kid_keys and #ix.order == n, full = true }
end

M.index_from = function(kept: any?, roots: { any }, cache: { [any]: any }?): any
\tif not kept or not kept.clean or not cache or #roots ~= #kept.keys or #roots == 0 then
\t\treturn kept_full(roots, cache)
\tend
\tlocal keys, parts = table.clone(kept.keys), table.clone(kept.parts)
\tlocal changed = {}
\tfor ri, root in roots do
\t\tlocal key = root.nodes or root
\t\tif key ~= kept.keys[ri] then
\t\t\tlocal p = cache[key]
\t\t\tif not p then
\t\t\t\tp = index_root(root)
\t\t\t\tcache[key] = p
\t\t\tend
\t\t\tkeys[ri], parts[ri] = key, p
\t\t\ttable.insert(changed, ri)
\t\tend
\tend
\tif #changed == 0 then
\t\t-- (a root written again with the same nodes: a picture, a font)
\t\treturn kept
\tend
\tif #changed * 4 > #roots then
\t\treturn kept_full(roots, cache)
\tend
\tlocal ix0 = kept.ix
\tlocal by = table.clone(ix0.by)
\tlocal kids = table.clone(ix0.kids)
\tfor _, ri in changed do
\t\tlocal old = kept.parts[ri]
\t\tfor _, n in old.list do
\t\t\tlocal id = n.id
\t\t\tif by[id] == n then
\t\t\t\tby[id] = nil
\t\t\tend
\t\tend
\t\tfor parent in old.kids do
\t\t\tif parent ~= "" then
\t\t\t\tkids[parent] = nil
\t\t\tend
\t\tend
\tend
\tfor _, ri in changed do
\t\tlocal p = parts[ri]
\t\tfor _, n in p.list do
\t\t\tlocal id = n.id
\t\t\tif by[id] ~= nil then
\t\t\t\treturn kept_full(roots, cache)
\t\t\tend
\t\t\tby[id] = n
\t\tend
\t\tfor parent, l in p.kids do
\t\t\tif parent ~= "" then
\t\t\t\tif kids[parent] ~= nil then
\t\t\t\t\treturn kept_full(roots, cache)
\t\t\t\tend
\t\t\t\tkids[parent] = l
\t\t\tend
\t\tend
\tend
\tfor _, ri in changed do
\t\tfor _, n in parts[ri].list do
\t\t\tn.root = ri
\t\tend
\tend
\tlocal order: { string } = table.create(#ix0.order)
\tlocal top: { string } = {}
\tfor _, p in parts do
\t\tlocal ids = ids_of(p)
\t\ttable.move(ids, 1, #ids, #order + 1, order :: any)
\t\tlocal t = p.kids[""]
\t\tif t then
\t\t\ttable.move(t, 1, #t, #top + 1, top)
\t\tend
\tend
\tkids[""] = top
\treturn { ix = { by = by, kids = kids, order = order }, keys = keys, parts = parts, clean = true }
end

return M
'''

MODEL = [
    ("\nreturn M\n", MODEL_TAIL),
]

ROTATE_OLD = ("\t\tlive_for({ n.id }, function(): (any?, any?)\n"
              "\t\t\treturn map, nil\n"
              "\t\tend)\n")
ROTATE_NEW = (
    "\t\t" + MARK + "drawn lifted, as a resize (D6): its Screen drawn once without it,\n"
    "\t\t-- then the turning layer alone at each move (again after an answer lands mid-drag)\n"
    "\t\tlocal placed = false\n"
    "\t\tfor _ = 1, 2 do\n"
    "\t\t\tfor k, item in lifted:peek() do\n"
    "\t\t\t\tif item.id == n.id and not item.after then\n"
    "\t\t\t\t\tlifted:set_key({ k, \"live\" }, { maps = { [n.id] = map } })\n"
    "\t\t\t\t\tplaced = true\n"
    "\t\t\t\tend\n"
    "\t\t\tend\n"
    "\t\t\tif placed then\n"
    "\t\t\t\tbreak\n"
    "\t\t\tend\n"
    "\t\t\tlocal o = lift_offset:peek()\n"
    "\t\t\tif o.dx ~= 0 or o.dy ~= 0 then\n"
    "\t\t\t\tlift_offset:set({ dx = 0, dy = 0 })\n"
    "\t\t\tend\n"
    "\t\t\tlift(d, { n.id }, true)\n"
    "\t\tend\n"
)

RESIZE_OLD = ("\t\t\tlocal lines_x, lines_y = {}, {}\n"
              "\t\t\tlocal all = table.clone(d.T.boxes)\n"
              "\t\t\tif d.T.parent then\n"
              "\t\t\t\ttable.insert(all, d.T.parent)\n"
              "\t\t\tend\n"
              "\t\t\tfor _, b in all do\n"
              "\t\t\t\tfor _, q in Model.xs_of(b) do\n"
              "\t\t\t\t\ttable.insert(lines_x, q)\n"
              "\t\t\t\tend\n"
              "\t\t\t\tfor _, q in Model.ys_of(b) do\n"
              "\t\t\t\t\ttable.insert(lines_y, q)\n"
              "\t\t\t\tend\n"
              "\t\t\tend\n")
RESIZE_NEW = ("\t\t\t" + MARK + "made once per drag (read only)\n"
              "\t\t\tlocal lines_x, lines_y = Model.snap_lines(d.T :: any)\n")

CANVAS = [
    ("\tlocal ix_cur: any = nil\n",
     "\tlocal ix_cur: any = nil\n\t" + MARK + "the last index and its parts: an edit swaps the roots it changed\n"
     "\tlocal ix_kept: any = nil\n"),
    ("\t\t\tix_cur = Model.index(roots:peek(), ix_parts)\n",
     "\t\t\tix_kept = Model.index_from(ix_kept, roots:peek(), ix_parts)\n\t\t\tix_cur = ix_kept.ix\n"),
    (ROTATE_OLD, ROTATE_NEW),
    (RESIZE_OLD, RESIZE_NEW),
]

EDITS = {"tab/model": MODEL, "tab/canvas": CANVAS}


def integrate(root, patch):
    model = (root / "tab/model.luau").read_text()
    if "local key = root.nodes or root" not in model:
        raise ValueError("latency_patch runs after speed_patch (the index keyed by a root's nodes)")
    for path, edits in EDITS.items():
        patch(root, path, edits)
