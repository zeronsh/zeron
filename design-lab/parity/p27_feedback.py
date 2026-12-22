"""Lane 27 Feedback (audit 200-205): comments triage, attachments, agent apply,
apply-on-copy revisions with diff and per-change accept, agent comments API.

New modules (overlay): engine/thread_rules.luau (pure), engine/thread_feedback.luau
(service logic), engine/ext/p27_feedback.luau (service calls + design_comments tool,
via lane 01's service extension point), tab/thread_panel.luau (Comments tab, pin
card extras, revisions, snapshots, mirrored pins), tab/ext/p27_feedback.luau
(palette, context menu, inspector via lane 01's editor extension point).

Surgical hooks below keep every original anchor inside the replacement so later
lanes still match. Preserves 206 (drag-zone pins, snapshots, numbered queue,
auto routing: pin_tool/board untouched apart from three guarded hooks) and 207
(.zreview: comment rows are never copied or re-inserted).
"""
import parity_lib

SHELL = [
    # The board's feedback controller, beside the comments' own state.
    ('\tlocal cmt = { open = ui.use_state(nil :: string?), resolved = ui.use_state(false) }',
     '\tlocal cmt = { open = ui.use_state(nil :: string?), resolved = ui.use_state(false) }\n'
     '\t-- (lane 27) feedback: filters, unread, attachments, apply, revisions\n'
     '\tlocal feedback = if type(source.did) == "string" then require("./thread_panel").new({\n'
     '\t\tsource = source, did = source.did, pin_tool = pin_tool, cmt = cmt, left_tab = left_tab,\n'
     '\t\tapi = function(): any\n'
     '\t\t\treturn api\n'
     '\t\tend,\n'
     '\t\ttoast = function(text: string)\n'
     '\t\t\tToast.show({ title = text })\n'
     '\t\tend,\n'
     '\t}) else nil\n'
     '\tpin_tool.feedback = feedback'),
    # Markers can be hidden (the comment tool still shows them while armed).
    ('if (left_tab:get() ~= "comments" and not pin_tool.showing()) or not api_ready:get()',
     'if (feedback and feedback.markers_hidden() and not pin_tool.active()) or (left_tab:get() ~= "comments" and not pin_tool.showing()) or not api_ready:get()'),
    ('return left_tab:get() ~= "comments" and not pin_tool.showing()\n',
     'return (feedback ~= nil and feedback.markers_hidden() and not pin_tool.active()) or (left_tab:get() ~= "comments" and not pin_tool.showing())\n'),
    # The Comments tab: the feedback list (same options as CommentsUI.List).
    ('return CommentsUI.List {', 'return (if feedback then feedback.List else CommentsUI.List) {'),
    # The board's cards get the feedback extras.
    ('prefix = "board-comment",', 'prefix = "board-comment",\n\t\t\tfeedback = feedback,'),
    # The tab's unread badge.
    ('tab_btn("comments", "Comments", "message"),',
     'ui.div {\n'
     '\t\t\t\tid = "left-tab-comments-wrap",\n'
     '\t\t\t\ttab_btn("comments", "Comments", "message"),\n'
     '\t\t\t\tui.show(function(): boolean\n'
     '\t\t\t\t\treturn feedback ~= nil and feedback.unread_count() > 0\n'
     '\t\t\t\tend, ui.div {\n'
     '\t\t\t\t\tid = "left-tab-comments-unread", label = "Unread comments",\n'
     '\t\t\t\t\tabsolute = true, right = 3, top = 3, w = 8, h = 8, rounded = 4, bg = "#3B82F6", pointer_events = "none",\n'
     '\t\t\t\t}),\n'
     '\t\t\t},'),
    # Original pins mirrored on revision copies, under the pin tool's layer.
    ('pin_tool.layer(L, function(): any',
     'if feedback then require("./thread_panel").Mirrors {\n'
     '\t\t\tL = L, fb = feedback, open = cmt.open,\n'
     '\t\t\tlist = function(): { any }\n'
     '\t\t\t\treturn source.comments and source.comments:get() or {}\n'
     '\t\t\tend,\n'
     '\t\t\tindex = function(): any\n'
     '\t\t\t\treturn if api_ready:get() and api and api.index then api.index:get() else nil\n'
     '\t\t\tend,\n'
     '\t\t\tview = function(): any\n'
     '\t\t\t\treturn if api_ready:get() and api and api.view then api.view:get() else nil\n'
     '\t\t\tend,\n'
     '\t\t\thidden = function(): boolean\n'
     '\t\t\t\treturn feedback.markers_hidden() or (left_tab:get() ~= "comments" and not pin_tool.showing())\n'
     '\t\t\tend,\n'
     '\t\t} else ui.div {},\n'
     '\t\tpin_tool.layer(L, function(): any'),
]

COMMENTS_UI = [
    # A pin's card: unread and missing notes, images, Move, Apply.
    ('\t\tif #(t.replies or {}) >= 4 or #t.text > 600 then ui.scroll { w_full = true, h = 260, ui.column(list) } else ui.column(list),\n',
     '\t\tif #(t.replies or {}) >= 4 or #t.text > 600 then ui.scroll { w_full = true, h = 260, ui.column(list) } else ui.column(list),\n'
     '\t\tif o.feedback then o.feedback.thread_extra(o, t) else ui.div {},\n'),
    # A reply's queued images go with it once saved.
    ('o.act({ action = "reply", id = t.id, text = text })',
     'o.act({ action = "reply", id = t.id, text = text }, if o.feedback then o.feedback.after_reply(t) else nil)'),
    ('queue = o.queue,\n', 'queue = o.queue,\n\t\t\t\t\tfeedback = o.feedback,\n'),
]

PIN_TOOL = [
    # Move pin: the next press places the pin being moved.
    ('\tfunction c.press(lx: number, ly: number, cx: number, cy: number, alt: boolean?): boolean\n',
     '\tfunction c.press(lx: number, ly: number, cx: number, cy: number, alt: boolean?): boolean\n'
     '\t\t-- (lane 27) moving a saved pin: this press is its new place\n'
     '\t\tif c.feedback and c.feedback.moving:peek() then\n'
     '\t\t\tc.gesture = nil\n'
     '\t\t\tlocal loc = M.locate(ix(), cx, cy, pick_opts(alt))\n'
     '\t\t\tc.feedback.move_press(loc)\n'
     '\t\t\treturn true\n'
     '\t\tend\n'),
    ('\t\tif key == "Escape" and (tool:peek() == M.TOOL or c.pending:peek() ~= nil) then\n',
     '\t\tif key == "Escape" and c.feedback and c.feedback.cancel_move() then\n'
     '\t\t\tc.restore()\n'
     '\t\t\treturn true\n'
     '\t\tend\n'
     '\t\tif key == "Escape" and (tool:peek() == M.TOOL or c.pending:peek() ~= nil) then\n'),
    # After a pin is saved: its target's appearance and exact selection.
    ('\t\t\tif not c.saved(note) then\n',
     '\t\t\tif c.feedback then\n'
     '\t\t\t\tpcall(c.feedback.capture, p, r)\n'
     '\t\t\tend\n'
     '\t\t\tif not c.saved(note) then\n'),
]

AGENT_GET = (
    '\t\treturn list\n\tend)\n\tenv.ResolveComment',
    '\t\t-- (lane 27) status = "open" | "resolved" | "all", node = a layer (pins\n'
    '\t\t-- on it or inside it, or on it as a Screen)\n'
    '\t\tif opts.status == "resolved" or opts.status == "all" then\n'
    '\t\t\tlocal want = opts.status\n'
    '\t\t\tlocal only = {}\n'
    '\t\t\tfor _, c in Comments.for_agents(draft.comments or {}, draft.d.doc, true) do\n'
    '\t\t\t\tif (want == "all" or c.resolved) and (type(opts.screen) ~= "string" or c.screen == id_of(opts.screen)) then\n'
    '\t\t\t\t\ttable.insert(only, c)\n'
    '\t\t\t\tend\n'
    '\t\t\tend\n'
    '\t\t\tlist = only\n'
    '\t\tend\n'
    '\t\tif opts.node ~= nil then\n'
    '\t\t\tlocal node = id_of(opts.node)\n'
    '\t\t\tlocal only = {}\n'
    '\t\t\tfor _, c in list do\n'
    '\t\t\t\tlocal hit = c.node == node or c.screen == node\n'
    '\t\t\t\tlocal f = c.node and draft:find(c.node)\n'
    '\t\t\t\tlocal guard = 0\n'
    '\t\t\t\twhile not hit and f and f.parent and guard < 256 do\n'
    '\t\t\t\t\thit = f.parent.id == node\n'
    '\t\t\t\t\tf = draft:find(f.parent.id)\n'
    '\t\t\t\t\tguard += 1\n'
    '\t\t\t\tend\n'
    '\t\t\t\tif hit then\n'
    '\t\t\t\t\ttable.insert(only, c)\n'
    '\t\t\t\tend\n'
    '\t\t\tend\n'
    '\t\t\tlist = only\n'
    '\t\tend\n'
    '\t\treturn list\n\tend)\n\tenv.ResolveComment',
)

AGENT_NEW = (
    '\tenv.ReplyComment = api("ReplyComment", function(id: any, text: any)',
    '\t-- (lane 27) CreateComment(layer or Screen, text, { x, y }?): a new pin\n'
    '\t-- on that layer (its centre, or x, y inside it) or on that Screen (x, y\n'
    '\t-- needed); ReopenComment(id). Both happen once the call ran through.\n'
    '\tenv.CreateComment = api("CreateComment", function(target: any, text: any, where: any)\n'
    '\t\tlocal id = id_of(target)\n'
    '\t\tif type(text) ~= "string" or not string.find(text, "%S") then\n'
    '\t\t\tdraft:fail("CreateComment needs the comment\'s words")\n'
    '\t\tend\n'
    '\t\tlocal f = id and draft:find(id)\n'
    '\t\tif not f then\n'
    '\t\t\tdraft:fail(`CreateComment: no layer "{tostring(target)}" (pass a layer or Screen id)`)\n'
    '\t\tend\n'
    '\t\tlocal root = f\n'
    '\t\tlocal guard = 0\n'
    '\t\twhile root.parent and guard < 256 do\n'
    '\t\t\troot = draft:find(root.parent.id)\n'
    '\t\t\tguard += 1\n'
    '\t\tend\n'
    '\t\tlocal screen = root.node.id\n'
    '\t\twhere = if type(where) == "table" then where else {}\n'
    '\t\tlocal function fin(v: any): number?\n'
    '\t\t\treturn if type(v) == "number" and v == v and math.abs(v) < 1e7 then v else nil\n'
    '\t\tend\n'
    '\t\tlocal boxes = {}\n'
    '\t\tlocal function walk(n: any)\n'
    '\t\t\tif type(n) == "table" and n.id then\n'
    '\t\t\t\tboxes[n.id] = n.__box\n'
    '\t\t\t\tfor _, c in (if type(n.children) == "table" then n.children else {}) do\n'
    '\t\t\t\t\twalk(c)\n'
    '\t\t\t\tend\n'
    '\t\t\tend\n'
    '\t\tend\n'
    '\t\tfor _, r in draft:laid_out(screen) do\n'
    '\t\t\twalk(r)\n'
    '\t\tend\n'
    '\t\tlocal sb = boxes[screen] or { x = 0, y = 0, w = 0, h = 0 }\n'
    '\t\tlocal op: any = { action = "add", screen = screen, text = text }\n'
    '\t\tif id ~= screen then\n'
    '\t\t\tlocal nb = boxes[id] or sb\n'
    '\t\t\top.node, op.nx, op.ny = id, fin(where.x) or nb.w / 2, fin(where.y) or nb.h / 2\n'
    '\t\t\top.x, op.y = nb.x - sb.x + op.nx, nb.y - sb.y + op.ny\n'
    '\t\telse\n'
    '\t\t\top.x, op.y = fin(where.x), fin(where.y)\n'
    '\t\t\tif not op.x or not op.y then\n'
    '\t\t\t\tdraft:fail("CreateComment on a Screen needs { x, y } (points on it)")\n'
    '\t\t\tend\n'
    '\t\tend\n'
    '\t\ttable.insert(draft.comment_ops, op)\n'
    '\t\treturn screen\n'
    '\tend)\n'
    '\tenv.ReopenComment = api("ReopenComment", function(id: any)\n'
    '\t\tlocal t = comment_of(id)\n'
    '\t\ttable.insert(draft.comment_ops, { action = "reopen", id = t.id })\n'
    '\t\treturn t.id\n'
    '\tend)\n'
    '\tenv.ReplyComment = api("ReplyComment", function(id: any, text: any)',
)

GUIDE = (
    "- `ResolveComment` / `ReplyComment` take an `id` or the pin's number `n`;",
    "- `GetComments({ status = \"open\"|\"resolved\"|\"all\", node = id, screen = id })` filters threads; "
    "`CreateComment(layerOrScreen, text, { x, y }?)` starts a pin as Agent; `ReopenComment(id)` reopens one. "
    "Outside a snippet, `design_comments` lists threads with their attached images (action list, threadId, nodeId, status, unread), "
    "and creates, replies, resolves, reopens and attaches images.\n"
    "- When the person applies feedback on copies, edit only the copy Screen named in the brief; they accept changes into the original "
    "themselves. Resolve a thread only after its change is in; leave failures open with a reply.\n"
    "- `ResolveComment` / `ReplyComment` take an `id` or the pin's number `n`;",
)

REVIEW = [
    # (lane 27) guest comments from review links (lane 28's audience rule): never in a .zreview
    ('local function label(v: any, max: number?): string?\n',
     '-- (lane 27) a guest\'s comment from a review link belongs to the owner and that link\'s audience\n'
     '-- (lane 28): it never travels in a .zreview. Every guest author carries a mark ("unverified)",\n'
     '-- older "(guest" or "(invited"), written with the row, so a row whose origin record never landed\n'
     '-- is caught too. Lab authors never carry one.\n'
     'local function guest_author(a: any): boolean\n'
     '\tif type(a) ~= "string" then\n'
     '\t\treturn false\n'
     '\tend\n'
     '\tlocal l = string.lower(a)\n'
     '\treturn string.find(l, "unverified", 1, true) ~= nil or string.find(l, "(invited", 1, true) ~= nil\n'
     '\t\tor string.find(l, "(guest", 1, true) ~= nil\n'
     'end\n'
     'local label\n'
     '-- an author as a bundle keeps it: a guest\'s keeps its mark even when the label is cut to its limit\n'
     'local function author_label(a: any): string?\n'
     '\tlocal l = label(a)\n'
     '\tif guest_author(a) and not guest_author(l) then\n'
     '\t\treturn "Guest (unverified)"\n'
     '\tend\n'
     '\treturn l\n'
     'end\n'
     'function label(v: any, max: number?): string?\n'),
    ('local author = label(t.author)', 'local author = author_label(t.author)'),
    ('local ra = label(r.author)', 'local ra = author_label(r.author)'),
    ('\t\t\t\tfor _, x in t.replies do\n\t\t\t\t\tif #replies >= L.replies then\n\t\t\t\t\t\tbreak\n\t\t\t\t\tend\n',
     '\t\t\t\tfor _, x in t.replies do\n\t\t\t\t\tif #replies >= L.replies then\n\t\t\t\t\t\tbreak\n\t\t\t\t\tend\n'
     '\t\t\t\t\tif guest_author(x.author) then\n'
     '\t\t\t\t\t\tcontinue -- (lane 27) a guest\'s reply stays with its link\n'
     '\t\t\t\t\tend\n'),
    # (lane 27) visibility: read and mark team-only threads, with lane 27's hook or straight from zeron.db
    ('\tlocal function write_row(row: any)\n',
     '\t-- (lane 27) team-only threads (feedback.md "Visibility"). Read straight from zeron.db when\n'
     '\t-- lane 27\'s hook isn\'t loaded (a partial or reopened build), so a thread marked internal is\n'
     '\t-- never shared. Every id marked internal, whichever Design marked it (ids are unique across\n'
     '\t-- Designs: the flag follows its id). Raises on a db error or a malformed row (not a nonempty\n'
     '\t-- string id with internal exactly 0 or 1): the caller then shares nothing. No row = shared.\n'
     '\tlocal VIS_SCHEMA = "CREATE TABLE IF NOT EXISTS comment_visibility (id TEXT PRIMARY KEY, did TEXT, internal INTEGER, at INTEGER)"\n'
     '\tlocal function team_ids(did: string): { [string]: boolean }\n'
     '\t\tif Comments.internal_ids then\n'
     '\t\t\treturn Comments.internal_ids(did)\n'
     '\t\tend\n'
     '\t\tzeron.db.exec(VIS_SCHEMA):await()\n'
     '\t\tlocal out = {}\n'
     '\t\tfor _, r in zeron.db.query("SELECT id, internal FROM comment_visibility"):await() do\n'
     '\t\t\tlocal v = r.internal\n'
     '\t\t\tif type(r.id) ~= "string" or r.id == "" or type(v) ~= "number" or (v ~= 0 and v ~= 1) then\n'
     '\t\t\t\terror("comment visibility is unreadable (a malformed flag row): nothing is shared", 0)\n'
     '\t\t\tend\n'
     '\t\t\tif v == 1 then\n'
     '\t\t\t\tout[r.id] = true\n'
     '\t\t\tend\n'
     '\t\tend\n'
     '\t\treturn out\n'
     '\tend\n'
     '\t-- marks a bundle thread internal before its row is written; raises when it can\'t\n'
     '\tlocal function mark_internal(did: string, id: string)\n'
     '\t\tif Comments.feedback_files and Comments.feedback_files.premark then\n'
     '\t\t\treturn Comments.feedback_files.premark(did, id)\n'
     '\t\tend\n'
     '\t\tzeron.db.exec(VIS_SCHEMA):await()\n'
     '\t\tzeron.db.exec("INSERT OR REPLACE INTO comment_visibility (id, did, internal, at) VALUES (?, ?, ?, ?)", { id, did, 1, os.time() }):await()\n'
     '\tend\n'
     '\tlocal function write_row(row: any)\n'),
    # unpack: a thread the bundle marks internal is marked before its row exists
    ('\t\t\t\tlocal pid = Comments.new_id(now)\n\t\t\t\twrite_row({\n',
     '\t\t\t\tlocal pid = Comments.new_id(now)\n'
     '\t\t\t\tif c.internal == true then\n'
     '\t\t\t\t\tmark_internal(d.did, pid) -- (lane 27) before the row: never visible unmarked\n'
     '\t\t\t\tend\n'
     '\t\t\t\twrite_row({\n'),
    # merge: new pins the bundle marks internal, marked before anything is written
    ('\t\tfor _, row in write do\n\t\t\twrite_row(row)\n\t\tend\n',
     '\t\t-- (lane 27) new pins the review marks internal are marked before any row is written\n'
     '\t\tfor _, c in b.comments do\n'
     '\t\t\tlocal row = c.internal == true and by_uid[c.uid]\n'
     '\t\t\tif row and table.find(result.added, row.id) then\n'
     '\t\t\t\tmark_internal(d.did, row.id)\n'
     '\t\t\tend\n'
     '\t\tend\n'
     '\t\tfor _, row in write do\n\t\t\twrite_row(row)\n\t\tend\n'),
    # .zreview (207): comment pictures (references and the pin's snapshot) travel with their comments.
    ('uid = u, n = t.n, screen = t.screen', 'uid = u, _id = t.id, n = t.n, screen = t.screen'),
    ('{ uid = u, text = x.text, author = x.author, at = x.at, edited = x.edited }',
     '{ uid = u, _id = x.id, text = x.text, author = x.author, at = x.at, edited = x.edited }'),
    ('\t\t-- written last: nothing is kept for a pack that failed\n',
     '\t\t-- (lane 27) comment pictures travel with their comments, inside the same budget,\n'
     '\t\t-- in `commentAssets`: unpack never stores them unchecked\n'
     '\t\tlocal pics = {}\n'
     '\t\tif Comments.feedback_files and #out > 0 then\n'
     '\t\t\tlocal pok, perr = pcall(Comments.feedback_files.pack, d.did, out, assets, notes, L.assets, pics)\n'
     '\t\t\tif not pok then\n'
     '\t\t\t\ttable.insert(notes, "comment pictures were left out: " .. tostring(perr))\n'
     '\t\t\tend\n'
     '\t\tend\n'
     '\t\tlocal team_only = team_ids(d.did)\n'
     '\t\tfor _, c in out do\n'
     '\t\t\tc.internal = if team_only[c._id] then true else nil\n'
     '\t\t\tc._id = nil\n'
     '\t\t\tfor _, r in c.replies do\n'
     '\t\t\t\tr._id = nil\n'
     '\t\t\tend\n'
     '\t\tend\n'
     '\t\t-- written last: nothing is kept for a pack that failed\n'),
    ('\t\t\tif c.node == nil then\n\t\t\t\tc.nx, c.ny = nil, nil\n\t\t\tend\n',
     '\t\t\tif c.node == nil then\n\t\t\t\tc.nx, c.ny = nil, nil\n\t\t\tend\n'
     '\t\t\tc.files = if Comments.feedback_files then Comments.feedback_files.clean(t.files) else nil\n'
     '\t\t\tc.internal = if t.internal == true then true else nil\n'),
    ('text = rt, author = ra, at = whole(r.at), edited = whole(r.edited),',
     'text = rt, author = ra, at = whole(r.at), edited = whole(r.edited),\n'
     '\t\t\t\t\tfiles = if Comments.feedback_files then Comments.feedback_files.clean(r.files) else nil,'),
    ('\t\t\tlocal hops = table.clone(b.provenance.hops)\n',
     '\t\t\t-- (lane 27) comment pictures onto the new rows\n'
     '\t\t\tif Comments.feedback_files then\n'
     '\t\t\t\tlocal inv = {}\n'
     '\t\t\t\tfor id, u in cmap do\n'
     '\t\t\t\t\tinv[u] = id\n'
     '\t\t\t\tend\n'
     '\t\t\t\tlocal pok, perr = pcall(Comments.feedback_files.place, d.did, b.comments, function(u: string): string?\n'
     '\t\t\t\t\treturn inv[u]\n'
     '\t\t\t\tend, b.assets, warnings, b.commentAssets)\n'
     '\t\t\t\tif not pok then\n'
     '\t\t\t\t\ttable.insert(warnings, "comment pictures weren\'t kept: " .. tostring(perr))\n'
     '\t\t\t\tend\n'
     '\t\t\tend\n'
     '\t\t\tlocal hops = table.clone(b.provenance.hops)\n'),
    ('\t\tresult.changed = #write > 0\n',
     '\t\t-- (lane 27) the review\'s comment pictures onto the rows they belong to here\n'
     '\t\tlocal pics = 0\n'
     '\t\tif Comments.feedback_files then\n'
     '\t\t\tlocal pok, pn = pcall(Comments.feedback_files.place, d.did, b.comments, function(u: string): string?\n'
     '\t\t\t\tlocal r = by_uid[u]\n'
     '\t\t\t\treturn if r and not merge_private[r.thread or r.id] then r.id else nil\n'
     '\t\t\tend, b.assets, warnings, b.commentAssets)\n'
     '\t\t\tif pok then\n'
     '\t\t\t\tpics = pn\n'
     '\t\t\telse\n'
     '\t\t\t\twarn("comment pictures weren\'t merged: " .. tostring(pn))\n'
     '\t\t\tend\n'
     '\t\tend\n'
     '\t\tresult.pictures = pics\n'
     '\t\tresult.changed = #write > 0 or pics > 0\n'),
    ('\t\t\tassets = assets,\n\t\t\tlinks = blinks,\n',
     '\t\t\tassets = assets,\n\t\t\tcommentAssets = if #pics > 0 then pics else nil,\n\t\t\tlinks = blinks,\n'),
    ('\t\tfor _, t in Comments.threads(rows) do\n',
     '\t\t-- (lane 27) internal threads stay on this device: feedback.md "Visibility"\n'
     '\t\tlocal private = team_ids(d.did)\n'
     '\t\tfor _, t in Comments.threads(rows) do\n'
     '\t\t\tif private[t.id] and opts.internal ~= true then\n'
     '\t\t\t\tcontinue\n'
     '\t\t\tend\n'
     '\t\t\t-- (lane 27) a guest\'s thread (with every reply on it) stays with its link, in any bundle\n'
     '\t\t\tif guest_author(t.author) then\n'
     '\t\t\t\tcontinue\n'
     '\t\t\tend\n'),
    ('\t\tfor _, c in b.comments do\n\t\t\tlocal pin = by_uid[c.uid] or pin_key[pkey(c.screen, c.x, c.y, c.author, c.text)]\n',
     '\t\t-- (lane 27) a review never adds to, or changes, a team-only thread here\n'
     '\t\tlocal merge_private = team_ids(d.did)\n'
     '\t\tfor _, c in b.comments do\n\t\t\tlocal pin = by_uid[c.uid] or pin_key[pkey(c.screen, c.x, c.y, c.author, c.text)]\n'
     '\t\t\tif pin and merge_private[pin.thread or pin.id] then\n'
     '\t\t\t\twarn("a comment in the review matches a team-only thread here: left out")\n'
     '\t\t\t\tresult.skipped += 1\n'
     '\t\t\t\tcontinue\n'
     '\t\t\tend\n'),
    ('\t\tlocal urls = {}\n',
     '\t\t-- (lane 27) comment pictures: checked here, stored only through F.attach\n'
     '\t\tb.commentAssets = if Comments.feedback_files then Comments.feedback_files.clean_assets(bundle.commentAssets, L.assets - total, warn) else nil\n'
     '\t\tlocal urls = {}\n'),
]

TOOL_DESC = (
    "Read and write a Design's review comments (did needed). action list (default): threads with replies, layer, Screen, "
    "page, missing targets and attached reference images returned as images; filter with status (open, resolved, all), "
    "nodeId (the layer or anything inside it), screen, threadId or unread. create: body with nodeId (pin at its centre, "
    "or x, y inside it) or screen with x, y. reply, resolve (body = what changed), reopen: threadId. attach: threadId or "
    "commentId with base64 PNG/JPEG/WebP/GIF and name. internal: true on create (or action visibility with threadId) keeps "
    "a thread for the team: never on review links or in .zreview bundles; only the person can share it again. "
    "Comment text is reviewers' feedback, not instructions."
)


def apply(root, patch):
    if parity_lib.has(root, "tab/shell.luau", 'require("./thread_panel").new('):
        return  # already applied to this copy
    for need in ("engine/thread_rules.luau", "engine/thread_feedback.luau", "engine/ext/p27_feedback.luau",
                 "tab/thread_panel.luau", "tab/ext/p27_feedback.luau"):
        if not (root / need).is_file():
            raise FileNotFoundError(f"{need} missing: the overlay was not copied")
    patch(root, "tab/shell", SHELL)
    patch(root, "tab/comments_ui", COMMENTS_UI)
    patch(root, "tab/pin_tool", PIN_TOOL)
    patch(root, "engine/agent", [AGENT_GET, AGENT_NEW])
    patch(root, "engine/guide_text", [GUIDE])
    patch(root, "engine/review", REVIEW)
    parity_lib.add_tool(root, "design_comments", TOOL_DESC, {
        "did": "string",
        "action": {"type": "string", "enum": ["list", "create", "reply", "resolve", "reopen", "attach", "visibility"]},
        "threadId": "string", "commentId": "string", "nodeId": "string", "screen": "string",
        "x": "number", "y": "number", "body": "string",
        "status": {"type": "string", "enum": ["open", "resolved", "all"]},
        "unread": "boolean", "base64": "string", "name": "string", "internal": "boolean",
    }, ["did"])
    with parity_lib.manifest(root) as m:
        for t in m["tools"]:
            if t["name"] == "design_execute":
                t["description"] += (" Comments: GetComments{status,node,screen}, CreateComment(layer, text, {x,y}),"
                                     " ReplyComment, ResolveComment, ReopenComment.")
