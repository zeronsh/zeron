"""Durable comment metadata: an optional `target` (what the pin is about, a
readable string) and `zone` (a box on the pin's Screen, {x, y, w, h} in
Screen-local design units) on the `add` comment action, kept through zeron.db,
the `comments` list, reloads, .zreview pack/unpack/merge and the agents' view
(design_state, GetComments, the review brief). Threads and replies carry the
pin's displayed number as `number` (= `n`); `add` returns { id, n, number },
`reply` returns { id, number }. Saved pins with a zone show its outline on the
board while pins show (Comments tab or the comment tool), stronger when the
pin is open.

Old rows and old bundles read as before: the new columns are added to an
existing table with ALTER TABLE, and if that is impossible the metadata is
dropped rather than any comment.

integrate(root, patch) runs on the integrated Luau, after comments_patch and
before id normalization.
"""

MAX_TARGET = 2200

RULES = [
    # Validation, shared by the service, the fixture source and review bundles.
    ('local function num(v: any): number?\n'
     '\treturn if type(v) == "number" and v == v and math.abs(v) < 1e7 then v else nil\n'
     'end\n',
     'local function num(v: any): number?\n'
     '\treturn if type(v) == "number" and v == v and math.abs(v) < 1e7 then v else nil\n'
     'end\n'
     '\n'
     '-- (pin storage) what a pin is about: readable text, valid UTF-8, at most\n'
     '-- MAX_TARGET bytes, control characters other than lines dropped, trimmed.\n'
     '-- Returns (target?, problem?): nil without a problem when absent or empty.\n'
     f'M.MAX_TARGET = {MAX_TARGET}\n'
     'function M.clean_target(v: any): (string?, string?)\n'
     '\tif v == nil then\n'
     '\t\treturn nil, nil\n'
     '\tend\n'
     '\tif type(v) ~= "string" then\n'
     '\t\treturn nil, "a comment\'s target is text"\n'
     '\tend\n'
     '\tif not utf8.len(v) then\n'
     '\t\treturn nil, "a comment\'s target isn\'t valid UTF-8"\n'
     '\tend\n'
     '\tif #v > M.MAX_TARGET then\n'
     '\t\treturn nil, `a comment\'s target is {M.MAX_TARGET} bytes at most`\n'
     '\tend\n'
     '\tv = string.gsub(v, "[\\0-\\8\\11\\12\\14-\\31\\127]", "")\n'
     '\tv = string.gsub(v, "^%s+", "")\n'
     '\tv = string.gsub(v, "%s+$", "")\n'
     '\treturn if v == "" then nil else v, nil\n'
     'end\n'
     '\n'
     '-- (pin storage) a box on the pin\'s Screen, { x, y, w, h } in its points:\n'
     '-- finite, w and h above 0. Returns (zone?, problem?), a fresh table.\n'
     'function M.clean_zone(v: any): (any?, string?)\n'
     '\tif v == nil then\n'
     '\t\treturn nil, nil\n'
     '\tend\n'
     '\tif type(v) ~= "table" then\n'
     '\t\treturn nil, "a comment\'s zone is { x, y, w, h }"\n'
     '\tend\n'
     '\tlocal x, y, w, h = num(v.x), num(v.y), num(v.w), num(v.h)\n'
     '\tif not x or not y or not w or not h then\n'
     '\t\treturn nil, "a comment\'s zone needs finite x, y, w and h"\n'
     '\tend\n'
     '\tif w <= 0 or h <= 0 then\n'
     '\t\treturn nil, "a comment\'s zone needs a width and height above 0"\n'
     '\tend\n'
     '\treturn { x = x, y = y, w = w, h = h }, nil\n'
     'end\n'),
    ('\t\tlocal count, top = 0, 0\n',
     '\t\tlocal target, target_bad = M.clean_target(args.target)\n'
     '\t\tif target_bad then\n'
     '\t\t\tfail(target_bad)\n'
     '\t\tend\n'
     '\t\tlocal zone, zone_bad = M.clean_zone(args.zone)\n'
     '\t\tif zone_bad then\n'
     '\t\t\tfail(zone_bad)\n'
     '\t\tend\n'
     '\t\tlocal count, top = 0, 0\n'),
    ('\t\t\tat = now, resolved = 0,\n\t\t}\n\t\ttable.insert(rows, row)\n\t\ttable.insert(changed, row)\n'
     '\t\treturn changed, deleted, { id = row.id, n = row.n }',
     '\t\t\tat = now, resolved = 0, target = target, zone = zone,\n\t\t}\n\t\ttable.insert(rows, row)\n\t\ttable.insert(changed, row)\n'
     '\t\treturn changed, deleted, { id = row.id, n = row.n, number = row.n }'),
    ('\t\treturn changed, deleted, { id = row.id }\n\telseif action == "edit" then',
     '\t\treturn changed, deleted, { id = row.id, number = root and root.n }\n\telseif action == "edit" then'),
    ('table.insert(t.replies, { id = r.id, text = r.text, author = r.author, chat = r.chat, at = r.at, edited = r.edited })',
     'table.insert(t.replies, { id = r.id, text = r.text, author = r.author, chat = r.chat, at = r.at, edited = r.edited, number = t.n })'),
    ('\t\tt.resolved = (t.resolved or 0) ~= 0\n',
     '\t\tt.resolved = (t.resolved or 0) ~= 0\n'
     '\t\tt.number = t.n\n'
     '\t\tt.zone = if type(t.zone) == "table" then table.clone(t.zone) else nil\n'),
]

COMMENTS = [
    ('M.new_id = R.new_id\n',
     'M.new_id = R.new_id\n'
     'M.MAX_TARGET = R.MAX_TARGET\n'
     'M.clean_target = R.clean_target\n'
     'M.clean_zone = R.clean_zone\n'
     '-- (pin storage) the metadata columns, added to an existing table; false\n'
     '-- when they couldn\'t be (comments are then kept without metadata)\n'
     'M.META_COLS = { "target", "zx", "zy", "zw", "zh" }\n'
     'M.has_meta = false\n'),
    ('\t\tready = true\n\t\tzeron.db.exec(SCHEMA):await()\n',
     '\t\tready = true\n\t\tzeron.db.exec(SCHEMA):await()\n'
     '\t\tfor _, def in { "target TEXT", "zx REAL", "zy REAL", "zw REAL", "zh REAL" } do\n'
     '\t\t\t-- (fails once the column exists: fine)\n'
     '\t\t\tpcall(function()\n'
     '\t\t\t\tzeron.db.exec(`ALTER TABLE comments ADD COLUMN {def}`):await()\n'
     '\t\t\tend)\n'
     '\t\tend\n'
     '\t\tM.has_meta = pcall(function()\n'
     '\t\t\tzeron.db.query("SELECT target, zx, zy, zw, zh FROM comments LIMIT 0"):await()\n'
     '\t\tend)\n'),
    ('\treturn out\nend\n\nfunction M.list(',
     '\tfor _, r in out do\n'
     '\t\tlocal zone = M.clean_zone({ x = r.zx, y = r.zy, w = r.zw, h = r.zh })\n'
     '\t\tr.zx, r.zy, r.zw, r.zh = nil, nil, nil, nil\n'
     '\t\tr.zone = zone\n'
     '\t\tr.target = M.clean_target(r.target)\n'
     '\tend\n'
     '\treturn out\nend\n\nfunction M.list('),
    (('local function write(row: any)', '-- One action, written.'),
     'local function write(row: any)\n'
     '\tschema()\n'
     '\tlocal cols = table.clone(COLS)\n'
     '\tlocal vals = {}\n'
     '\tfor i, c in COLS do\n'
     '\t\tlocal v = row[c]\n'
     '\t\tvals[i] = if v == nil then "" else v\n'
     '\tend\n'
     '\tif M.has_meta then\n'
     '\t\tlocal z = M.clean_zone(row.zone)\n'
     '\t\tlocal t = M.clean_target(row.target)\n'
     '\t\tfor _, v in { t or "", z and z.x or "", z and z.y or "", z and z.w or "", z and z.h or "" } do\n'
     '\t\t\ttable.insert(vals, v)\n'
     '\t\tend\n'
     '\t\tfor _, c in M.META_COLS do\n'
     '\t\t\ttable.insert(cols, c)\n'
     '\t\tend\n'
     '\tend\n'
     '\texec(`INSERT OR REPLACE INTO comments ({table.concat(cols, ", ")}) VALUES ({string.rep("?, ", #cols - 1)}?)`, vals)\n'
     'end\n'
     '-- (pin storage) one row as this module writes it, for engine/review\n'
     'M.write_row = write\n'
     '\n'),
    ('\t\t\ttable.insert(texts, tostring(t.text or ""))\n',
     '\t\t\ttable.insert(texts, tostring(t.text or ""))\n'
     '\t\t\ttable.insert(texts, tostring(t.target or ""))\n'),
    ('\t\t\t\ttable.insert(replies, { text = txt(r.text), author = r.author })',
     '\t\t\t\ttable.insert(replies, { text = txt(r.text), author = r.author, number = t.n })'),
    ('resolved = t.resolved or nil, replies = if #replies > 0 then replies else nil,',
     'resolved = t.resolved or nil, replies = if #replies > 0 then replies else nil,\n'
     '\t\t\t\tnumber = t.n, target = if t.target then txt(t.target) else nil,\n'
     '\t\t\t\tzone = if t.zone then { x = t.zone.x, y = t.zone.y, w = t.zone.w, h = t.zone.h } else nil,'),
]

REVIEW = [
    # Rows written through Comments, with the metadata columns when present.
    ('\tlocal function write_row(row: any)\n\t\tlocal vals = {}',
     '\tlocal function write_row(row: any)\n'
     '\t\tif Comments.write_row then\n'
     '\t\t\treturn Comments.write_row(row)\n'
     '\t\tend\n'
     '\t\tlocal vals = {}'),
    ('\tlocal MAX_TEXT = Comments.MAX_TEXT or 4000\n',
     '\tlocal MAX_TEXT = Comments.MAX_TEXT or 4000\n'
     '\t-- (pin storage) a bundle\'s target and zone, nil when absent or not valid\n'
     '\tlocal function meta_target(v: any): string?\n'
     '\t\treturn if Comments.clean_target then (Comments.clean_target(v)) else nil\n'
     '\tend\n'
     '\tlocal function meta_zone(v: any): any?\n'
     '\t\treturn if Comments.clean_zone then (Comments.clean_zone(v)) else nil\n'
     '\tend\n'),
    # validate: kept from the bundle when valid, else left out with a note
    ('\t\t\t\ttext = text, author = author,\n\t\t\t\tat = whole(t.at), edited = whole(t.edited),\n',
     '\t\t\t\ttext = text, author = author,\n\t\t\t\tat = whole(t.at), edited = whole(t.edited),\n'
     '\t\t\t\ttarget = meta_target(t.target), zone = meta_zone(t.zone),\n'),
    ('\t\t\tif c.node == nil then\n\t\t\t\tc.nx, c.ny = nil, nil\n\t\t\tend\n',
     '\t\t\tif c.node == nil then\n\t\t\t\tc.nx, c.ny = nil, nil\n\t\t\tend\n'
     '\t\t\tif (t.target ~= nil and c.target == nil and t.target ~= "") or (t.zone ~= nil and c.zone == nil) then\n'
     '\t\t\t\twarn(`comment {i} in the bundle has a target or zone that can\'t be read: left out`)\n'
     '\t\t\tend\n'),
    # pack
    ('\t\t\t\t\ttext = t.text, author = t.author, at = t.at, edited = t.edited,\n\t\t\t\t\tresolved = tonumber(r.resolved) or 0,\n',
     '\t\t\t\t\ttext = t.text, author = t.author, at = t.at, edited = t.edited,\n\t\t\t\t\tresolved = tonumber(r.resolved) or 0,\n'
     '\t\t\t\t\ttarget = t.target, zone = t.zone,\n'),
    # unpack
    ('\t\t\t\t\ttext = c.text, author = c.author, at = c.at or now, resolved = c.resolved, edited = c.edited,\n',
     '\t\t\t\t\ttext = c.text, author = c.author, at = c.at or now, resolved = c.resolved, edited = c.edited,\n'
     '\t\t\t\t\ttarget = c.target, zone = c.zone,\n'),
    # merge: a new pin keeps its metadata (pins already here are left alone)
    ('\t\t\t\t\tat = c.at or now, resolved = c.resolved, edited = c.edited,\n\t\t\t\t}\n',
     '\t\t\t\t\tat = c.at or now, resolved = c.resolved, edited = c.edited,\n'
     '\t\t\t\t\ttarget = c.target, zone = c.zone,\n\t\t\t\t}\n'),
    # brief for agents
    ('\t\t\ttable.insert(texts, c.text)\n',
     '\t\t\ttable.insert(texts, c.text)\n\t\t\ttable.insert(texts, c.target or "")\n'),
    ('\t\t\tlocal on = if c.node then ` on layer "{names[c.node] or c.node}"` else ""\n',
     '\t\t\tlocal on = if c.node then ` on layer "{names[c.node] or c.node}"` else ""\n'
     '\t\t\tif c.target then\n'
     '\t\t\t\ton ..= ` about {fenced(c.target)}`\n'
     '\t\t\tend\n'
     '\t\t\tif c.zone then\n'
     '\t\t\t\ton ..= string.format(" in zone (%d, %d, %d x %d)", math.floor(c.zone.x + 0.5), math.floor(c.zone.y + 0.5), math.floor(c.zone.w + 0.5), math.floor(c.zone.h + 0.5))\n'
     '\t\t\tend\n'),
]

SHELL = [
    # Each board pin with its zone in board points.
    ('\t\t\t\ttable.insert(out, { t = t, x = v.x + x * v.zoom, y = v.y + y * v.zoom })',
     '\t\t\t\tlocal zr = nil\n'
     '\t\t\t\tlocal z = t.zone\n'
     '\t\t\t\tif type(z) == "table" and type(z.x) == "number" and type(z.w) == "number" then\n'
     '\t\t\t\t\tzr = { x = v.x + (sb.bounds[1] + z.x) * v.zoom, y = v.y + (sb.bounds[2] + z.y) * v.zoom, w = z.w * v.zoom, h = z.h * v.zoom }\n'
     '\t\t\t\tend\n'
     '\t\t\t\ttable.insert(out, { t = t, x = v.x + x * v.zoom, y = v.y + y * v.zoom, zone = zr })'),
]

COMMENTS_UI = [
    # A pin's zone outline, under the pins; stronger while the pin is open.
    ('\tlocal function pin(e: any): Node\n\t\tlocal t = e.t\n\t\tlocal id = t.id\n\t\treturn ui.button {\n',
     '\tlocal zoned = ui.computed(function(): { any }\n'
     '\t\tlocal out = {}\n'
     '\t\tfor _, e in pins:get() do\n'
     '\t\t\tif type(e.zone) == "table" and e.zone.w > 0 and e.zone.h > 0 then\n'
     '\t\t\t\ttable.insert(out, e)\n'
     '\t\t\tend\n'
     '\t\tend\n'
     '\t\treturn out\n'
     '\tend)\n'
     '\tlocal function zone_box(e: any): Node\n'
     '\t\tlocal t = e.t\n'
     '\t\tlocal id = t.id\n'
     '\t\tlocal function z(): any\n'
     '\t\t\tlocal q = at(id)\n'
     '\t\t\treturn if q and q.zone then q.zone else { x = -10000, y = -10000, w = 0, h = 0 }\n'
     '\t\tend\n'
     '\t\tlocal color = if t.resolved then PIN_DONE else PIN_BG\n'
     '\t\treturn ui.div {\n'
     '\t\t\tid = `{p}-zone-{t.n}`,\n'
     '\t\t\tabsolute = true,\n'
     '\t\t\tleft = function(): number\n'
     '\t\t\t\treturn z().x\n'
     '\t\t\tend,\n'
     '\t\t\ttop = function(): number\n'
     '\t\t\t\treturn z().y\n'
     '\t\t\tend,\n'
     '\t\t\tw = function(): number\n'
     '\t\t\t\treturn z().w\n'
     '\t\t\tend,\n'
     '\t\t\th = function(): number\n'
     '\t\t\t\treturn z().h\n'
     '\t\t\tend,\n'
     '\t\t\tborder = 2,\n'
     '\t\t\tborder_color = color,\n'
     '\t\t\tbg = color .. "1A",\n'
     '\t\t\trounded = 2,\n'
     '\t\t\topacity = function(): number\n'
     '\t\t\t\treturn if o.open:get() == id then 1 else 0.55\n'
     '\t\t\tend,\n'
     '\t\t\tpointer_events = "none",\n'
     '\t\t}\n'
     '\tend\n'
     '\tlocal function pin(e: any): Node\n\t\tlocal t = e.t\n\t\tlocal id = t.id\n\t\treturn ui.button {\n'),
    ('\t\tpointer_events = "none", -- (the pins and cards in it still take the pointer)\n\t\tui.each(pins, pin, {',
     '\t\tpointer_events = "none", -- (the pins and cards in it still take the pointer)\n'
     '\t\tui.each(zoned, zone_box, {\n'
     '\t\t\tkey = function(e: any): string\n'
     '\t\t\t\treturn `zone|{e.t.id}|{e.t.n}|{e.t.resolved}`\n'
     '\t\t\tend,\n'
     '\t\t}),\n'
     '\t\tui.each(pins, pin, {'),
]


def integrate(root, patch):
    patch(root, "tab/comments_rules", RULES)
    patch(root, "engine/comments", COMMENTS)
    patch(root, "engine/review", REVIEW)
    patch(root, "tab/shell", SHELL)
    patch(root, "tab/comments_ui", COMMENTS_UI)
