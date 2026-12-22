"""A dropped layer no longer jumps back to its old place.

While a layer is dragged, a copy of it lies over the board: recorded once, its canvas moved along by
`lift_offset`. When the answer came, tab/canvas.luau recorded the copy anew at the new place and set
the offset to 0 in the same step. A canvas is shown from tiles, and those can come many frames after
the recording: until then the old tiles showed without the offset, the layer at its old place again.

Now the offset never goes back while the canvas may still show an earlier recording:
  the answer is what the copy shows   the copy stays as it is, recording and offset
  it isn't (snapped, laid out, cut)   recorded anew, but from the offset of that moment (`base`), so old
                                      tiles and new ones are both where the window shows the layer
  the copy has gone                   the offset is 0 again only after the empty canvas had time to show
It also stays longer (the board's own tiles were missing for up to 50 ms after it went), it no longer goes
because the service confirms what was drawn already, and it goes at once when what it shows has changed.
"""

TAB = "tab/canvas"


def apply(root, patch):
    f = root / f"{TAB}.luau"
    if not f.is_file():
        return  # (the loader test's stand-in tree)
    text = f.read_text()
    if "local Stay: any" in text or "local lift_offset = " not in text:
        return  # applied already, or not an assembled plugin
    edits = [
        # the rules, in one table (the function is near Luau's 200 locals)
        ("\tlocal lift_offset = ui.use_state({ dx = 0, dy = 0 })\n",
         "\tlocal lift_offset = ui.use_state({ dx = 0, dy = 0 })\n"
         "\t-- (lab-perf/edit copy stays) What is let go lies over the board until the board has drawn it. Tiles can come\n"
         "\t-- many frames after a recording, so the offset never goes back while the copy's canvas may show an earlier\n"
         "\t-- one: what is lifted is recorded from `base`, the offset of that moment.\n"
         "\tlocal Stay: any = { on = false, seq = 0, base = { dx = 0, dy = 0 }, seen = {}, under = false, MS = 500, UNDER_MS = 150, REST_MS = 1000 }\n"
         "\t-- What it waits for. A timer made while an effect runs ends with that effect's next run, here the next answer,\n"
         "\t-- so this effect makes them: it runs again only when something else is waited for.\n"
         "\tStay.wait = ui.use_state({ ms = 0, seq = -1 })\n"
         "\tui.effect(function()\n"
         "\t\tlocal w = Stay.wait:get()\n"
         "\t\tif w.seq < 0 then\n"
         "\t\t\treturn\n"
         "\t\tend\n"
         "\t\tui.after(w.ms, function()\n"
         "\t\t\tif Stay.seq ~= w.seq then\n"
         "\t\t\t\treturn\n"
         "\t\t\tend\n"
         "\t\t\tif Stay.on then\n"
         "\t\t\t\tStay.leave()\n"
         "\t\t\telse\n"
         "\t\t\t\tStay.base = { dx = 0, dy = 0 }\n"
         "\t\t\t\tlift_offset:set(Stay.base)\n"
         "\t\t\tend\n"
         "\t\tend)\n"
         "\tend)\n"
         "\tfunction Stay.place(base: any, map: any): any\n"
         "\t\treturn if base.dx == 0 and base.dy == 0 then map else Draw.compose(Draw.translate(-base.dx, -base.dy), map)\n"
         "\tend\n"
         "\t-- an item's live state (or none), recorded from `base`\n"
         "\tfunction Stay.live(base: any, id: string, live: any): any\n"
         "\t\tif base.dx == 0 and base.dy == 0 then\n"
         "\t\t\treturn live\n"
         "\t\tend\n"
         "\t\tlocal out = if live then table.clone(live) else {}\n"
         "\t\tout.maps = if out.maps then table.clone(out.maps) else {}\n"
         "\t\tout.maps[id] = Stay.place(base, out.maps[id] or Draw.translate(0, 0))\n"
         "\t\treturn out\n"
         "\tend\n"
         "\tfunction Stay.lift(items: { any })\n"
         "\t\tStay.on = false\n"
         "\t\tStay.seq += 1\n"
         "\t\tStay.base = lift_offset:peek()\n"
         "\t\tfor _, item in items do\n"
         "\t\t\titem.base = Stay.base\n"
         "\t\t\titem.live = Stay.live(Stay.base, item.id, item.live)\n"
         "\t\t\titem.start = item.live\n"
         "\t\tend\n"
         "\t\tlifted:set(items)\n"
         "\tend\n"
         "\tfunction Stay.leave()\n"
         "\t\tStay.on = false\n"
         "\t\tif #lifted:peek() == 0 then\n"
         "\t\t\treturn\n"
         "\t\tend\n"
         "\t\tlifted:set({})\n"
         "\t\tStay.seq += 1\n"
         "\t\tStay.wait:set({ ms = Stay.REST_MS, seq = Stay.seq })\n"
         "\tend\n"
         "\tlocal function near(a: any, b: any): boolean\n"
         "\t\treturn a == b or (type(a) == \"number\" and type(b) == \"number\" and math.abs(a - b) <= 0.01)\n"
         "\tend\n"
         "\tlocal function alike(a: any, b: any): boolean\n"
         "\t\tif a == b then\n"
         "\t\t\treturn true\n"
         "\t\tend\n"
         "\t\tif type(a) ~= \"table\" or type(b) ~= \"table\" then\n"
         "\t\t\treturn false\n"
         "\t\tend\n"
         "\t\tfor k, v in a do\n"
         "\t\t\tif not alike(v, b[k]) then\n"
         "\t\t\t\treturn false\n"
         "\t\t\tend\n"
         "\t\tend\n"
         "\t\tfor k in b do\n"
         "\t\t\tif a[k] == nil then\n"
         "\t\t\t\treturn false\n"
         "\t\t\tend\n"
         "\t\tend\n"
         "\t\treturn true\n"
         "\tend\n"
         "\t-- whether `b` is `a` moved by dx, dy and nothing else (its parent may be another one)\n"
         "\tfunction Stay.same(a: any, b: any, dx: number, dy: number): boolean\n"
         "\t\tif #a.nodes ~= #b.nodes or a.op0 ~= b.op0 then\n"
         "\t\t\treturn false\n"
         "\t\tend\n"
         "\t\tfor k, x in a.nodes do\n"
         "\t\t\tlocal y = b.nodes[k]\n"
         "\t\t\tfor f, v in x do\n"
         "\t\t\t\tlocal w = y[f]\n"
         "\t\t\t\tlocal ok\n"
         "\t\t\t\tif k == 1 and f == \"p\" then\n"
         "\t\t\t\t\tok = true\n"
         "\t\t\t\telseif f == \"box\" and w then\n"
         "\t\t\t\t\tok = near(v.x + dx, w.x) and near(v.y + dy, w.y) and near(v.w, w.w) and near(v.h, w.h)\n"
         "\t\t\t\telseif f == \"xf\" and w then\n"
         "\t\t\t\t\tok = v.a == w.a and v.b == w.b and v.c == w.c and v.d == w.d and near(v.e + dx, w.e) and near(v.f + dy, w.f)\n"
         "\t\t\t\telse\n"
         "\t\t\t\t\tok = alike(v, w)\n"
         "\t\t\t\tend\n"
         "\t\t\t\tif not ok then\n"
         "\t\t\t\t\treturn false\n"
         "\t\t\t\tend\n"
         "\t\t\tend\n"
         "\t\t\tfor f in y do\n"
         "\t\t\t\tif x[f] == nil and not (k == 1 and f == \"p\") then\n"
         "\t\t\t\t\treturn false\n"
         "\t\t\t\tend\n"
         "\t\t\tend\n"
         "\t\tend\n"
         "\t\treturn true\n"
         "\tend\n"
         "\t-- whether a layer's mask, or one around it, cuts it on the board: the copy can't show that\n"
         "\tfunction Stay.masked(i: any, id: string): boolean\n"
         "\t\tlocal n = i.by[id]\n"
         "\t\twhile n do\n"
         "\t\t\tif n.it.mk then\n"
         "\t\t\t\treturn true\n"
         "\t\t\tend\n"
         "\t\t\tn = i.by[n.parent]\n"
         "\t\tend\n"
         "\t\treturn false\n"
         "\tend\n"
         "\t-- whether what's around them cuts nothing off any of them (`ris`: the Screen of each), and whether something on\n"
         "\t-- the board lies over one: asked of the box around all of them first, so each layer of the Screen is looked at once\n"
         "\tfunction Stay.around(i: any, list: { any }, items: { any }, ris: { number }): (boolean, boolean)\n"
         "\t\tlocal whole = true\n"
         "\t\tlocal boxes, from, low, first = {}, {}, {}, math.huge\n"
         "\t\tlocal x0, y0, x1, y1 = math.huge, math.huge, -math.huge, -math.huge\n"
         "\t\tfor k, item in items do\n"
         "\t\t\tlocal bs = {}\n"
         "\t\t\tfor _, it in item.nodes do\n"
         "\t\t\t\tlocal n = i.by[it.id]\n"
         "\t\t\t\tif not n then\n"
         "\t\t\t\t\treturn false, true\n"
         "\t\t\t\tend\n"
         "\t\t\t\ttable.insert(bs, n.bounds)\n"
         "\t\t\tend\n"
         "\t\t\tlocal b = Model.union(bs) :: any\n"
         "\t\t\tfor _, c in item.clips or {} do\n"
         "\t\t\t\tlocal m, q = 8, i.by[c.id].bounds -- (8: room for its strokes)\n"
         "\t\t\t\tfor _, r in (c.shape and c.shape.r) or {} do\n"
         "\t\t\t\t\tm = math.max(m, 8 + (tonumber(r) or 0))\n"
         "\t\t\t\tend\n"
         "\t\t\t\tif c.xf or (c.shape and c.shape.k == \"ellipse\") or not Model.contains({ q[1] + m, q[2] + m, q[3] - 2 * m, q[4] - 2 * m }, b) then\n"
         "\t\t\t\t\twhole = false\n"
         "\t\t\t\tend\n"
         "\t\t\tend\n"
         "\t\t\tboxes[k], from[k] = b, i.by[item.id].at + #item.nodes\n"
         "\t\t\tlow[ris[k]] = math.min(low[ris[k]] or math.huge, from[k])\n"
         "\t\t\tfirst = math.min(first, ris[k])\n"
         "\t\t\tx0, y0 = math.min(x0, b[1]), math.min(y0, b[2])\n"
         "\t\t\tx1, y1 = math.max(x1, b[1] + b[3]), math.max(y1, b[2] + b[4])\n"
         "\t\tend\n"
         "\t\tfor ri, at in low do\n"
         "\t\t\tlocal nodes = list[ri].nodes\n"
         "\t\t\tfor q = at, #nodes do\n"
         "\t\t\t\tlocal n = i.by[nodes[q].id]\n"
         "\t\t\t\tlocal a = n and n.bounds\n"
         "\t\t\t\tif a and not nodes[q].hidden and a[1] < x1 and a[2] < y1 and a[1] + a[3] > x0 and a[2] + a[4] > y0 then\n"
         "\t\t\t\t\tfor k, b in boxes do\n"
         "\t\t\t\t\t\tif from[k] <= q and ris[k] == ri and Model.meets(a, b) then\n"
         "\t\t\t\t\t\t\treturn whole, true\n"
         "\t\t\t\t\t\tend\n"
         "\t\t\t\t\tend\n"
         "\t\t\t\tend\n"
         "\t\t\tend\n"
         "\t\tend\n"
         "\t\tfor r = first + 1, #list do\n"
         "\t\t\tlocal top = list[r].nodes and list[r].nodes[1]\n"
         "\t\t\tlocal n = top and i.by[top.id]\n"
         "\t\t\tif n then\n"
         "\t\t\t\tfor k, b in boxes do\n"
         "\t\t\t\t\tif ris[k] < r and Model.meets(n.bounds, b) then\n"
         "\t\t\t\t\t\treturn whole, true\n"
         "\t\t\t\t\tend\n"
         "\t\t\t\tend\n"
         "\t\t\tend\n"
         "\t\tend\n"
         "\t\treturn whole, false\n"
         "\tend\n"),
        # something else shown live takes the copy away (the arrow keys right after a drop)
        ("\tlocal function set_live(per_root: { [number]: any })\n",
         "\tlocal function set_live(per_root: { [number]: any })\n"
         "\t\tif Stay.on and next(per_root) ~= nil then\n"
         "\t\t\tStay.leave()\n"
         "\t\tend\n"),
        ("\t\tset_live(hide)\n\t\tlifted:set(items)\n",
         "\t\tset_live(hide)\n\t\tStay.lift(items)\n"),
        ("\t\tlocal o = lift_offset:peek()\n\t\tif o.dx ~= dx or o.dy ~= dy then\n\t\t\tlift_offset:set({ dx = dx, dy = dy })\n\t\tend\n",
         "\t\tlocal o, ox, oy = lift_offset:peek(), Stay.base.dx + dx, Stay.base.dy + dy\n"
         "\t\tif o.dx ~= ox or o.dy ~= oy then\n\t\t\tlift_offset:set({ dx = ox, dy = oy })\n\t\tend\n"),
        ("lifted:set_key({ k, \"live\" }, { maps = { [item.id] = r.map }, boxes = { [item.id] = { w = r.w, h = r.h } } })",
         "lifted:set_key({ k, \"live\" }, Stay.live(item.base, item.id, { maps = { [item.id] = r.map }, boxes = { [item.id] = { w = r.w, h = r.h } } }))"),
        ("lifted:set_key({ li, \"live\" }, { maps = { [item.id] = sm } })",
         "lifted:set_key({ li, \"live\" }, Stay.live(item.base, item.id, { maps = { [item.id] = sm } }))"),
        ("\t\t\t\tif item.id == n.id and not item.after then\n\t\t\t\t\tlifted:set_key({ k, \"live\" }, { maps = { [n.id] = map } })\n",
         "\t\t\t\tif item.id == n.id and not Stay.on then\n\t\t\t\t\tlifted:set_key({ k, \"live\" }, Stay.live(item.base, n.id, { maps = { [n.id] = map } }))\n"),
        ("\t\t\tlocal o = lift_offset:peek()\n\t\t\tif o.dx ~= 0 or o.dy ~= 0 then\n\t\t\t\tlift_offset:set({ dx = 0, dy = 0 })\n\t\t\tend\n\t\t\tlift(d, { n.id }, true)\n",
         "\t\t\tlift(d, { n.id }, true)\n"),
        ("\t\t\t\tlifted:set_key({ k, \"live\" }, live)\n",
         "\t\t\t\tlifted:set_key({ k, \"live\" }, Stay.live(item.base, item.id, live))\n"),
        # the answer
        ("\t-- it stays a little longer, drawn from the answer (where the board will\n"
         "\t-- draw it, same pixels), when a second copy over the board can't look\n"
         "\t-- different: opaque all through, no shadows.\n"
         "\tlocal SETTLE_MS = 150\n\tlocal settle_seq = 0\n",
         "\t-- it stays a little longer, when a second copy over the board can't look\n"
         "\t-- different: opaque all through, no shadows, no mask.\n"),
        ("\t\tif items[1].after then\n\t\t\treturn false\n\t\tend\n\t\tlocal i = ix:peek()\n\t\tlocal list = roots:peek()\n\t\tlocal out = {}\n\t\tfor _, item in items do\n"
         "\t\t\tlocal it2 = lift_item(i, list, item.id, true)\n\t\t\tif not it2 or not opaque(it2.nodes, it2.op0) then\n\t\t\t\treturn false\n\t\t\tend\n"
         "\t\t\tit2.after = true\n\t\t\ttable.insert(out, it2)\n\t\tend\n"
         "\t\tsettle_seq += 1\n\t\tlocal seq = settle_seq\n\t\tlift_offset:set({ dx = 0, dy = 0 })\n\t\tlifted:set(out)\n"
         "\t\tui.after(SETTLE_MS, function()\n\t\t\tlocal now = lifted:peek()\n\t\t\tif settle_seq == seq and now[1] and now[1].after then\n\t\t\t\tlifted:set({})\n\t\t\tend\n\t\tend)\n\t\treturn true\n",
         "\t\tlocal i = ix:peek()\n\t\tlocal list = roots:peek()\n\t\tlocal o = lift_offset:peek()\n"
         "\t\tlocal out, ris, keep = {}, {}, true\n"
         "\t\tfor k, item in items do\n"
         "\t\t\tlocal it2, ri = lift_item(i, list, item.id, true)\n"
         "\t\t\tif not it2 or Stay.masked(i, item.id) or not opaque(it2.nodes, it2.op0) then\n\t\t\t\treturn false\n\t\t\tend\n"
         "\t\t\tif Stay.on then\n"
         "\t\t\t\t-- (a later answer: it stays as long as that shows the same, and nothing new over it)\n"
         "\t\t\t\tif not (Stay.seen[k] and Stay.same(Stay.seen[k], it2, 0, 0) and alike(Stay.seen[k].clips, it2.clips)) then\n\t\t\t\t\treturn false\n\t\t\t\tend\n"
         "\t\t\telse\n"
         "\t\t\t\tkeep = keep and item.live == item.start and Stay.same(item, it2, o.dx - item.base.dx, o.dy - item.base.dy)\n"
         "\t\t\tend\n"
         "\t\t\ttable.insert(out, it2)\n"
         "\t\t\ttable.insert(ris, ri :: number)\n"
         "\t\tend\n"
         "\t\tif Stay.on and Stay.under then\n\t\t\treturn true\n\t\tend\n"
         "\t\tlocal whole, under = Stay.around(i, list, out, ris)\n"
         "\t\tif Stay.on then\n\t\t\treturn not under\n\t\tend\n"
         "\t\tStay.seen, Stay.under = table.clone(out), under\n"
         "\t\tif not (keep and whole) then\n"
         "\t\t\tStay.lift(table.move(out, 1, #out, 1, {}))\n"
         "\t\tend\n"
         "\t\tStay.on = true\n"
         "\t\tStay.seq += 1\n"
         "\t\t-- (what lies over it on the board is under the copy: there it goes sooner)\n"
         "\t\tStay.wait:set({ ms = if under then Stay.UNDER_MS else Stay.MS, seq = Stay.seq })\n\t\treturn true\n"),
        ("\t\tif settle(items) then\n\t\t\treturn\n\t\tend\n\t\tlifted:set({})\n\t\tlift_offset:set({ dx = 0, dy = 0 })\n\tend)\n"
         "\tlocal function drop_lifted()\n\t\tif #lifted:peek() > 0 then\n\t\t\tlifted:set({})\n\t\tlift_offset:set({ dx = 0, dy = 0 })\n\t\tend\n\tend\n",
         "\t\tif not settle(items) then\n\t\t\tStay.leave()\n\t\tend\n\tend)\n"
         "\tui.effect(function() -- (its words being typed show on the board's side)\n"
         "\t\tif editing:get() and Stay.on then\n\t\t\tStay.leave()\n\t\tend\n\tend)\n"
         "\tlocal function drop_lifted()\n\t\tStay.leave()\n\tend\n"),
        ("\t\t\t\t\tlocal path = Draw.shape_path(it, Draw.local_map(it), 0)\n\t\t\t\t\tif path then\n\t\t\t\t\t\tc:clip(path)\n\t\t\t\t\t\tn += 1\n",
         "\t\t\t\t\tlocal path = Draw.shape_path(it, Stay.place(item.base, Draw.local_map(it)), 0)\n\t\t\t\t\tif path then\n\t\t\t\t\t\tc:clip(path)\n\t\t\t\t\t\tn += 1\n"),
    ]
    landing = "\t\tif #list == 0 or #lifted:get() > 0 then -- (a drag shows its own)\n"
    if landing in text:  # (stream h's stand-ins: not in the installed version)
        edits.append((landing, "\t\tif #list == 0 or (#lifted:get() > 0 and not Stay.on) then -- (a drag shows its own)\n"))
    patch(root, TAB, edits)
