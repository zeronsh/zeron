--!nonstrict
-- Design Lab feedback in the editor (audit 200–205): the Comments tab's
-- list, extras on a pin's card, the revisions to review, and the snapshot a
-- new pin keeps. Service calls: engine/ext/p27_feedback.luau.
--
--   List         Open / Resolved filter, unread rows, missing targets,
--                attachment counts, Refresh, Show or hide markers, Resolve
--                all, Mark all read, per-thread Apply / Resolve / Reopen,
--                Apply selected or all, direct or on copies
--   Revisions    per copy: each change with a check, Accept selected,
--                Accept all, Show copy, Show original, Keep copy, Discard
--   thread_extra on a pin's card: unread and missing notes, the snapshot,
--                reference images (add, open, remove), images for the next
--                reply, Move pin, Apply, Apply on copy
--   capture      after a pin is saved: the target's appearance and the exact
--                selection, kept with it
--
-- Wired by design-lab/parity/p27_feedback.py (shell, comments_ui, pin_tool).

local ui = require("./pointer").ui
local Kit = require("./kit")
local Look = require("./look")
local CM = require("./comments")
local Guard = require("./guard")
local Assets = require("./assets")
local Draw = require("./draw")
local z = require("../zeron")("design-lab")

local M = {}

M.THUMB = 44
M.SNAP_PX = 480
M.MAX_FILES = 8
M.BOARD_DRAFT_MAX = 16000 -- a brief longer than this goes to a new chat draft
local CLEAR = "#00000000"
local PIN_BG = "#FFC21A"
local PIN_FG = "#1A1A1A"
local PIN_DONE = "#8A8A93"
local UNREAD = "#3B82F6"

-- A comment's author label: CM.who with a chat title only when it names
-- the chat ("Agent · Checkout fixes"); a chat without a title, or one this
-- device doesn't know, reads "Agent", never "Agent · Agent".
function M.who(c: any, chat_title: ((string?) -> string?)?): string
	return CM.who(c, function(id: string?): string?
		local t = if chat_title then chat_title(id) else nil
		if type(t) ~= "string" then
			return nil
		end
		local s = string.gsub(t, "^%s*(.-)%s*$", "%1")
		if s == "" or s == id or string.lower(s) == "agent" then
			return nil
		end
		return s
	end)
end

-- A changed property's value as the revision card shows it.
function M.show_value(v: any): string
	if v == nil then
		return "none"
	end
	if type(v) == "number" then
		return if v == math.floor(v) then tostring(v) else string.format("%.2f", v)
	end
	if type(v) == "string" or type(v) == "boolean" then
		return tostring(v)
	end
	return "changed"
end

-- did → controller (the pin tool's save hook finds its board here)
M.by_did = {} :: { [string]: any }
local boards = require("./pointer").still_open.of(M.by_did)

-- Decoded pictures by image key, shared by every board in the window.
local pics: { [string]: any } = {}
local asked: { [string]: boolean } = {}
local pics_rev = ui.state("lab.feedback.pics", 0)

local function plural(n: number, one: string, many: string?): string
	return if n == 1 then `1 {one}` else `{n} {many or (one .. "s")}`
end

local function text(L: any, s: any, o: any?): Node
	o = o or {}
	return ui.text {
		s, literal = true, text_size = o.size or 12, weight = o.weight, color = o.color or L.fg, font = Look.UI,
		truncate = o.truncate, wrap = o.wrap, lines = o.lines, grow = o.grow, min_w = if o.truncate then 0 else nil, shrink = o.shrink, w_full = o.w_full,
	}
end

local function chip(L: any, icon: string?, label: string, color: string?): Node
	return ui.row {
		h = 20, px = 6, gap = 4, rounded = 6, items = "center", shrink = 0, bg = L.field,
		if icon then Kit.icon(icon, 11, color or L.muted) else ui.div { w = 0 },
		ui.text { label, text_size = 11, color = color or L.muted, font = Look.UI },
	}
end

local function icon_btn(L: any, id: string, label: string, icon: string, fn: () -> (), on: any?): Node
	return ui.button {
		id = id, label = label, tooltip = Kit.tip(L, label), tooltip_placement = { side = "bottom", offset = 6 },
		w = 24, h = 24, p = 0, rounded = 6, border = 0, items = "center", justify = "center", shrink = 0,
		bg = function(): string
			local v = on
			if type(v) == "function" then
				v = v()
			end
			return if v then L.field_active else CLEAR
		end,
		hover = { bg = L.hover }, focus = { outline = 1, outline_color = L.accent }, color = L.muted,
		on_click = fn,
		Kit.icon(icon, 13),
	}
end

-- ── the controller ───────────────────────────────────────────────────────

-- o = { source, did, api() → canvas api?, pin_tool, cmt = { open,
-- resolved }, left_tab (state), toast(text) }
function M.new(o: any): any
	local fb: any = {}
	local source = o.source
	local did = o.did
	local service = Guard.service(z.service())
	local function toast(s: string)
		if o.toast then
			o.toast(s)
		else
			z.toast(s)
		end
	end
	local function fail_toast(what: string)
		return function(err: any)
			local msg = string.gsub(tostring(err), "^[%w_]+: ", "")
			toast(`{what}: {msg}`)
		end
	end
	fb.state = ui.state(`design.{did}.feedback`, { threads = {}, revisions = {}, unread = 0 } :: any)
	fb.markers = ui.state(`lab.feedback.markers.{did}`, true)
	fb.selected = ui.use_state({} :: { [string]: boolean })
	fb.mode = ui.state("lab.feedback.mode", "direct")
	fb.busy = ui.use_state(false)
	fb.moving = ui.use_state(nil :: string?)
	fb.keys = ui.use_state({} :: { [string]: { [string]: boolean } }) -- revision → unchecked change keys
	fb.pending = {} :: { [string]: { any } } -- thread → images for its next reply
	fb.pending_rev = ui.use_state(0)
	-- the board's agent field (tab/board.luau), taken here while the board
	-- builds: ui.state isn't for callbacks
	fb.board_draft = ui.state("lab.draft." .. did, "")
	local loading = false
	local again = false
	boards.put(did, fb, fb)

	function fb.load()
		if loading then
			again = true
			return
		end
		loading = true
		service:call("feedback_state", { did = did }):after(function(r: any)
			loading = false
			if type(r) == "table" and type(r.threads) == "table" then
				fb.state:set(r)
			end
			if again then
				again = false
				fb.load()
			end
		end, function(err: any)
			loading = false
			print(`feedback_state: {tostring(err)}`)
		end)
	end
	fb.load()
	-- (fb.load coalesces bursts itself. A ui.after debounce here left the
	-- revisions stale after an undo at runtime, so events load directly.)
	local offs = {}
	for _, name in { "comments", "feedback", "changed" } do
		local ok, off = pcall(function()
			return service:on(name, function(e: any)
				if type(e) == "table" and e.did == did then
					fb.load()
				end
			end)
		end)
		if ok then
			table.insert(offs, off)
		else
			print(`feedback: no {name} events: {tostring(off)}`)
		end
	end

	-- thread id → its extras (unread, missing, files, …)
	function fb.extra(id: string): any
		for _, x in fb.state:get().threads or {} do
			if x.id == id then
				return x
			end
		end
		return {}
	end
	local function extra_peek(id: string): any
		for _, x in fb.state:peek().threads or {} do
			if x.id == id then
				return x
			end
		end
		return {}
	end
	function fb.unread_count(): number
		return fb.state:get().unread or 0
	end
	function fb.markers_hidden(): boolean
		return fb.markers:get() == false
	end
	function fb.toggle_markers()
		fb.markers:set(not (fb.markers:peek() ~= false))
		toast(if fb.markers:peek() then "Markers shown" else "Markers hidden")
	end
	function fb.seen(ids: { string }?)
		service:call("comment_seen", { did = did, ids = ids }):after(function()
			fb.load()
		end, function() end)
	end

	-- the shell's session, for chat delivery
	local function session(): string?
		local pt = o.pin_tool
		if pt and pt.session then
			local ok, s = pcall(pt.session)
			if ok then
				return s
			end
		end
		return nil
	end

	-- The brief is never sent for the person. On a board beside a chat it
	-- goes into that chat's composer (which can hold their own draft); on a
	-- board of its own, into the board's agent field ("Open in chat" sends
	-- it the board's usual way). → "chat" | "board"
	local function deliver(prompt: string): string
		local sid = session()
		if not sid and #prompt <= M.BOARD_DRAFT_MAX then
			local draft = fb.board_draft
			local had = draft:peek()
			draft:set(if type(had) == "string" and had ~= "" then had .. "\n\n" .. prompt else prompt)
			return "board"
		end
		if sid then
			z.open({ session = sid })
		else
			z.open("home")
		end
		ui.invoke("zeron.compose.insert", { text = prompt, session = sid, newDraft = sid == nil })
		ui.invoke("plugin.design-lab.open_tab", {
			page = { plugin = "design-lab", id = "workspace" }, kind = "design", icon = "palette",
			title = string.sub(source.name or "Design", 1, 80), data = { key = did, did = did, alongside = true },
		})
		return "chat"
	end

	-- Apply threads `ids` (nil: every open one) through an agent.
	function fb.apply(ids: { string }?, mode: string?)
		if fb.busy:peek() then
			return
		end
		mode = mode or fb.mode:peek()
		fb.busy:set(true)
		service:call("feedback_brief", { did = did, ids = ids, mode = mode }):after(function(r: any)
			fb.busy:set(false)
			if type(r) ~= "table" or type(r.prompt) ~= "string" then
				toast("Failed to send feedback to the agent")
				return
			end
			if #r.prompt > 60000 then
				toast("That brief is too long. Apply fewer threads at a time.")
				return
			end
			local where = deliver(r.prompt)
			fb.selected:set({})
			local n = #(r.threads or {})
			local into = if where == "board" then "Brief ready below" else `{plural(n, "thread")} in chat`
			toast(if mode == "copies" then `{into}, copies made` else into)
			for _, note in r.notes or {} do
				toast(note)
			end
			fb.load()
		end, function(err: any)
			fb.busy:set(false)
			fail_toast("Failed to send feedback to the agent")(err)
		end)
	end

	-- Internal (team only: never on review links or in .zreview bundles) or shared.
	function fb.set_internal(t: any, internal: boolean)
		service:call("comment_visibility", { did = did, id = t.id, internal = internal }):after(function()
			toast(if internal then `#{t.n} is internal` else `#{t.n} is shared in reviews`)
			fb.load()
		end, fail_toast("Visibility not changed"))
	end

	function fb.bulk(action: string, ids: { string }?)
		service:call("comment_bulk", { did = did, action = action, ids = ids }):after(function(r: any)
			local n = if type(r) == "table" then r.count or 0 else 0
			if action == "resolve" then
				toast(if n == 1 then "Comment resolved" else `{n} comments resolved`)
			elseif action == "reopen" then
				toast(if n == 1 then "Comment reopened" else `{n} comments reopened`)
			else
				toast(if n == 1 then "Comment deleted" else `{n} comments deleted`)
			end
			if type(r) == "table" and r.failed then
				toast("Failed to update comment")
			end
			fb.selected:set({})
			fb.load()
		end, fail_toast("Failed to update comment"))
	end

	-- Jump to a pin's target: its page (lane 02 `reveal`, when there), the
	-- layer when it's still there, else its Screen.
	function fb.reveal(t: any)
		local api = o.api()
		local x = extra_peek(t.id)
		service:call("reveal", { did = did, id = if x.missing == nil and t.node then t.node else t.screen }):after(function() end, function() end)
		if api then
			if t.node and x.missing == nil and api.zoom_to_node then
				pcall(api.zoom_to_node, t.node)
			elseif t.screen and x.missing ~= "screen" and api.zoom_to_root then
				pcall(api.zoom_to_root, t.screen)
			end
		end
		if x.unread then
			fb.seen({ t.id })
		end
	end

	-- ── moving a pin ─────────────────────────────────────────────────────

	function fb.start_move(t: any)
		fb.moving:set(t.id)
		if o.pin_tool and o.pin_tool.arm then
			o.pin_tool.arm()
		end
		if o.cmt then
			o.cmt.open:set(nil)
		end
		toast(`Click where pin {t.n} goes. Esc cancels.`)
	end
	-- The pin tool's press while moving: true when it was ours.
	function fb.move_press(loc: any): boolean
		local id = fb.moving:peek()
		if not id then
			return false
		end
		fb.moving:set(nil)
		if not loc then
			toast("Pins go on a Screen")
			return true
		end
		service:call("comment_move", { did = did, id = id, screen = loc.screen, x = loc.x, y = loc.y, node = loc.node, nx = loc.nx, ny = loc.ny }):after(function()
			toast("Pin moved")
			if o.pin_tool and o.pin_tool.restore then
				o.pin_tool.restore()
			end
			if o.cmt then
				-- (reopened once the list has the moved row, so the card shows its new Screen)
				o.cmt.open:set(nil)
				ui.after(350, function()
					if o.cmt.open:peek() == nil then
						o.cmt.open:set(id)
					end
				end)
			end
		end, fail_toast("Pin not moved"))
		return true
	end
	function fb.cancel_move(): boolean
		if fb.moving:peek() then
			fb.moving:set(nil)
			return true
		end
		return false
	end

	-- ── attachments ──────────────────────────────────────────────────────

	function fb.picture(key: string?): any?
		local _ = pics_rev:get()
		if not key then
			return nil
		end
		if pics[key] then
			return pics[key]
		end
		if not asked[key] then
			asked[key] = true
			ui.after(0, function()
				service:call("image_get", { key = key }):after(function(img: any)
					if type(img) ~= "table" or type(img.base64) ~= "string" or not (ui :: any).decode_image then
						return
					end
					ui.decode_image(img.base64):after(function(bm: any)
						pics[key] = bm
						pics_rev:set(pics_rev:peek() + 1)
					end, function() end)
				end, function() end)
			end)
		end
		return nil
	end

	local function read_files(title: string, room: number, done: (list: { any }) -> ())
		if room <= 0 then
			toast(`A comment keeps {M.MAX_FILES} images at most`)
			return
		end
		ui.open_files({ title = title, multiple = true } :: any):after(function(files: any)
			local list = {}
			for _, f in files or {} do
				if #list < room then
					table.insert(list, f)
				end
			end
			if #(files or {}) > room then
				toast(`A comment keeps {M.MAX_FILES} images at most`)
			end
			local out, left = {}, #list
			if left == 0 then
				return
			end
			for _, f in list do
				local name = if type(f) == "table" then (f.name or f.path) else tostring(f)
				Assets.read_base64(f, function(b64: string?)
					if b64 then
						table.insert(out, { base64 = b64, name = name })
					else
						toast(`Image unavailable: {tostring(name)}`)
					end
					left -= 1
					if left == 0 then
						done(out)
					end
				end)
			end
		end, function() end)
	end

	local function attach_all(comment: string, list: { any }, done: (() -> ())?)
		local left = #list
		if left == 0 then
			if done then
				done()
			end
			return
		end
		for _, it in list do
			service:call("comment_attach", { did = did, comment = comment, base64 = it.base64, name = it.name }):after(function()
				left -= 1
				if left == 0 then
					fb.load()
					if done then
						done()
					end
				end
			end, function(err: any)
				left -= 1
				fail_toast(`Upload failed ({tostring(it.name)})`)(err)
				if left == 0 then
					fb.load()
				end
			end)
		end
	end

	function fb.add_images(comment: string, have: number)
		read_files("Attach images", M.MAX_FILES - have, function(list)
			attach_all(comment, list)
		end)
	end
	function fb.remove_file(f: any)
		service:call("comment_detach", { did = did, id = f.id }):after(function()
			fb.load()
		end, fail_toast("Failed to update comment"))
	end
	function fb.queue_reply_images(thread: string)
		local have = #(fb.pending[thread] or {})
		read_files("Attach images to reply", M.MAX_FILES - have, function(list)
			fb.pending[thread] = fb.pending[thread] or {}
			for _, it in list do
				table.insert(fb.pending[thread], it)
			end
			fb.pending_rev:set(fb.pending_rev:peek() + 1)
		end)
	end
	-- The card's reply was saved: its queued images go with it.
	function fb.after_reply(t: any): (ok: boolean, r: any) -> ()
		return function(ok: boolean, r: any)
			local list = fb.pending[t.id]
			if ok and type(r) == "table" and type(r.id) == "string" and list and #list > 0 then
				fb.pending[t.id] = nil
				fb.pending_rev:set(fb.pending_rev:peek() + 1)
				attach_all(r.id, list)
			end
		end
	end

	-- ── snapshots ────────────────────────────────────────────────────────

	-- After the pin tool saved pin `r.id` from draft `p`: the target's
	-- appearance as drawn now and the exact selection, kept with it.
	function fb.capture(p: any, r: any)
		if type(r) ~= "table" or type(r.id) ~= "string" or type(p) ~= "table" then
			return
		end
		local sel = {}
		for _, s in (p.snap and p.snap.selection) or {} do
			if type(s) == "table" and type(s.id) == "string" then
				table.insert(sel, s.id)
			end
		end
		local rect = p.rect
		service:call("comment_context", { did = did, id = r.id, selection = sel, rect = rect }):after(function() end, function() end)
		if type(rect) ~= "table" or not rect.w or rect.w <= 0 or rect.h <= 0 or not ui.render_canvas then
			return
		end
		local root = nil
		for _, x in source.roots:peek() or {} do
			if p.loc and x.id == p.loc.screen then
				root = x
			end
		end
		local b = root and root.nodes and root.nodes[1] and root.nodes[1].box
		if not b then
			return
		end
		local pad = 16
		local x0 = math.max(b.x, rect.x - pad)
		local y0 = math.max(b.y, rect.y - pad)
		local x1 = math.min(b.x + b.w, rect.x + rect.w + pad)
		local y1 = math.min(b.y + b.h, rect.y + rect.h + pad)
		local w, h = x1 - x0, y1 - y0
		if w <= 1 or h <= 1 then
			return
		end
		local scale = math.min(2, M.SNAP_PX / math.max(w, h, 1))
		Draw.ensure(Draw.picture_keys(root.nodes), function()
			local ok, promise = pcall(ui.render_canvas, function(c: Canvas)
				Draw.draw_root(c, root)
			end, { width = w, height = h, scale = scale, x = x0, y = y0 })
			if not ok then
				return
			end
			promise:after(function(png: string)
				service:call("comment_attach", { did = did, comment = r.id, base64 = png, name = "snapshot.png", kind = "snapshot" }):after(function()
					fb.load()
				end, function(err: any)
					print(`snapshot: {tostring(err)}`)
				end)
			end, function() end)
		end)
	end

	-- ── revisions ────────────────────────────────────────────────────────

	local function unchecked(rid: string): { [string]: boolean }
		return fb.keys:peek()[rid] or {}
	end
	function fb.toggle_key(rid: string, key: string)
		local all = table.clone(fb.keys:peek())
		local m = table.clone(all[rid] or {})
		m[key] = if m[key] then nil else true
		all[rid] = m
		fb.keys:set(all)
	end
	function fb.accept(rev: any, all: boolean)
		local keys: any = "all"
		if not all then
			keys = {}
			local off = unchecked(rev.rid)
			for _, ch in rev.changes or {} do
				if not off[ch.key] then
					table.insert(keys, ch.key)
				end
			end
			if #keys == 0 then
				toast("No changes selected")
				return
			end
		end
		service:call("feedback_accept", { did = did, rid = rev.rid, keys = keys }):after(function(r: any)
			local n = if type(r) == "table" then r.accepted or 0 else 0
			toast(if n == 1 then "1 change accepted" else `{n} changes accepted`)
			local k = 0
			for _ in (if type(r) == "table" and type(r.kept) == "table" then r.kept else {}) do
				k += 1
			end
			if k > 0 then
				toast(if k == 1 then "Your newer edit on 1 layer was kept" else `Your newer edits on {k} layers were kept`)
			end
			if type(r) == "table" and r.failed then
				for k, why in r.failed do
					toast(`{k}: {why}`)
					break
				end
			end
			fb.load()
		end, fail_toast("Changes not accepted"))
	end
	function fb.close(rev: any, remove: boolean)
		service:call("feedback_close", { did = did, rid = rev.rid, remove = remove }):after(function()
			toast(if remove then "Copy discarded" else "Revision closed, copy kept")
			fb.load()
		end, fail_toast("Revision not closed"))
	end
	function fb.show(id: string?)
		local api = o.api()
		if id and api and api.zoom_to_root then
			pcall(api.zoom_to_root, id)
		end
	end
	-- copy id → open revision (for pins mirrored on copies)
	function fb.copy_of(): { [string]: any }
		local out = {}
		for _, r in fb.state:get().revisions or {} do
			out[r.copy] = r
		end
		return out
	end

	function fb.dispose()
		for _, off in offs do
			pcall(function()
				if type(off) == "function" then
					off()
				elseif type(off) == "table" and off.off then
					off:off()
				end
			end)
		end
		boards.drop(did, fb) -- (another tab on this Design keeps its own)
	end

	fb.List = function(lo: any): Node
		return M.List(fb, lo)
	end
	fb.thread_extra = function(co: any, t: any): Node
		return M.ThreadExtra(fb, co, t)
	end
	return fb
end

-- ── the list ─────────────────────────────────────────────────────────────

local function revisions(fb: any, L: any, p: string): Node
	return ui.presence(function(): string
		local parts = {}
		for _, r in fb.state:get().revisions or {} do
			table.insert(parts, `{r.rid}:{#(r.changes or {})}:{tostring(r.problem)}:{tostring(r.copyName)}`)
			for _, ch in r.changes or {} do
				table.insert(parts, ch.key)
			end
		end
		for rid, m in fb.keys:get() do
			for k in m do
				table.insert(parts, `{rid}-{k}`)
			end
		end
		return table.concat(parts, "|")
	end, function(_: string): Node
		local revs = fb.state:peek().revisions or {}
		if #revs == 0 then
			return ui.div { h = 0 }
		end
		local col: any = { id = `{p}-revisions`, w_full = true, px = 8, pt = 4, pb = 8, gap = 6 }
		for _, rev in revs do
			local off = fb.keys:peek()[rev.rid] or {}
			local card: any = {
				id = `{p}-revision-{rev.rid}`, role = "group", label = `Revision of {tostring(rev.screenName or rev.screen)}`,
				w_full = true, p = 8, gap = 6, rounded = 8, bg = L.field, font = Look.UI,
			}
			local count = #(rev.changes or {})
			table.insert(card, ui.row {
				w_full = true, gap = 6, items = "center",
				Kit.icon("copy", 13, L.muted),
				text(L, tostring(rev.copyName or "Revision"), { weight = 600, truncate = true, grow = 1 }),
				ui.text { if count == 0 then "No changes yet" else plural(count, "change"), text_size = 11, color = L.faint, font = Look.UI, shrink = 0 },
			})
			table.insert(card, ui.row {
				w_full = true, gap = 2, items = "center",
				icon_btn(L, `{p}-rev-orig-{rev.rid}`, "Show original", "target", function()
					fb.show(rev.screen)
				end),
				icon_btn(L, `{p}-rev-copy-{rev.rid}`, "Show copy", "eye", function()
					fb.show(rev.copy)
				end),
				ui.div { grow = 1 },
				icon_btn(L, `{p}-rev-keep-{rev.rid}`, "Close and keep copy", "check", function()
					fb.close(rev, false)
				end),
				icon_btn(L, `{p}-rev-discard-{rev.rid}`, "Discard copy", "trash", function()
					fb.close(rev, true)
				end),
			})
			if rev.problem then
				table.insert(card, ui.row { gap = 6, items = "center", Kit.icon("alert", 12, L.danger or L.muted), text(L, rev.problem, { size = 11, color = L.muted }) })
			end
			for i, ch in rev.changes or {} do
				if i > 40 then
					table.insert(card, text(L, `{#rev.changes - 40} more`, { size = 11, color = L.faint }))
					break
				end
				local key = ch.key
				table.insert(card, ui.row {
					id = `{p}-change-{i}-{rev.rid}`, w_full = true, gap = 6, items = "start",
					ui.button {
						id = `{p}-change-check-{i}-{rev.rid}`, label = `Accept {ch.summary or key}`,
						w = 20, h = 20, p = 0, rounded = 5, border = 0, items = "center", justify = "center", shrink = 0,
						bg = CLEAR, hover = { bg = L.hover }, focus = { outline = 1, outline_color = L.accent },
						on_click = function()
							fb.toggle_key(rev.rid, key)
						end,
						ui.div {
							w = 14, h = 14, rounded = 4, items = "center", justify = "center", border = 1,
							border_color = if off[key] then (L.chk_br or L.border) else (L.chk_on or L.accent),
							bg = if off[key] then (L.chk_off or CLEAR) else (L.chk_on or L.accent),
							if off[key] then ui.div {} else Kit.icon("check", 10, L.chk_mark or "#FFFFFF", 2.4),
						},
					},
					ui.column {
						grow = 1, min_w = 0, gap = 1,
						ui.row {
							w_full = true, gap = 4, items = "center",
							Kit.icon(if ch.kind == "added" then "plus" elseif ch.kind == "removed" then "minus" else "pencil", 11, L.muted),
							text(L, ch.summary or key, { size = 12, truncate = true, grow = 1 }),
						},
						(function(): Node
							local lines: any = { w_full = true, gap = 0 }
							for j, pr in ch.props or {} do
								if j > 3 then
									break
								end
								local function v(s: string, grow: number): Node
									return ui.text { s, literal = true, text_size = 11, color = L.faint, font = Look.UI, truncate = true, shrink = grow, grow = grow, min_w = 0 }
								end
								table.insert(lines, ui.row {
									w_full = true, gap = 3, items = "center", min_w = 0,
									v(`{pr.key}:`, 0),
									v(M.show_value(pr.before), 1),
									Kit.icon("chev", 10, L.faint),
									v(M.show_value(pr.after), 1),
								})
							end
							if type(ch.kept) == "table" and #ch.kept > 0 then
								table.insert(lines, ui.row {
									w_full = true, gap = 4, items = "center", min_w = 0,
									Kit.icon("alert", 10, L.faint),
									ui.text { `Yours kept: {table.concat(ch.kept, ", ")}`, literal = true, text_size = 11, color = L.faint, font = Look.UI, truncate = true, shrink = 1, min_w = 0 },
								})
							end
							return ui.column(lines)
						end)(),
					},
				})
			end
			if count > 0 then
				table.insert(card, ui.row {
					w_full = true, gap = 6, items = "center",
					Kit.button(L, { id = `{p}-rev-accept-{rev.rid}`, label = "Accept selected", kind = "primary", grow = 1, h = 26, on_click = function()
						fb.accept(rev, false)
					end }),
					Kit.button(L, { id = `{p}-rev-accept-all-{rev.rid}`, label = "Accept all", grow = 1, h = 26, on_click = function()
						fb.accept(rev, true)
					end }),
				})
			end
			table.insert(col, ui.column(card))
		end
		return ui.column(col)
	end, { w_full = true })
end

-- The Comments tab. `lo` as CommentsUI.List's: { L, prefix, list (state),
-- names(), first(), resolved (state), picked(), chat_title, pick(t) }.
function M.List(fb: any, lo: any): Node
	local L = lo.L
	local p = lo.prefix
	local function filter(): string
		return if lo.resolved:get() then "resolved" else "open"
	end
	-- Unread rows stay lit while the tab shows them, then count as read.
	local lit = ui.use_state({} :: { [string]: boolean })
	local function key(): string
		local parts = { filter(), tostring(lo.picked()), tostring(fb.mode:get()), tostring(fb.busy:get()), tostring(fb.markers:get()) }
		for id in fb.selected:get() do
			table.insert(parts, "s" .. id)
		end
		for id in lit:get() do
			table.insert(parts, "l" .. id)
		end
		for _, t in lo.list:get() do
			table.insert(parts, `{t.id}.{t.n}.{t.resolved}.{t.screen}.{#(t.replies or {})}.{t.text}`)
		end
		for _, x in fb.state:get().threads or {} do
			table.insert(parts, `{x.id}:{x.unread}:{tostring(x.missing)}:{#(x.files or {})}:{tostring(x.sent)}`)
		end
		for id, n in lo.names() do
			table.insert(parts, `{id}={n}`)
		end
		return table.concat(parts, "\1")
	end
	local function open_list(): { any }
		local out = {}
		for _, t in lo.list:peek() or {} do
			if not t.resolved then
				table.insert(out, t)
			end
		end
		return out
	end
	local function selected_ids(): { string }
		local out = {}
		for _, t in lo.list:peek() or {} do
			if fb.selected:peek()[t.id] and not t.resolved then
				table.insert(out, t.id)
			end
		end
		return out
	end

	local head = ui.column {
		w_full = true, shrink = 0, px = 8, pt = 6, pb = 4, gap = 6,
		ui.row {
			w_full = true, gap = 4, items = "center",
			ui.div {
				grow = 1, min_w = 0,
				Kit.seg(L, {
					value = filter,
					options = {
						{ value = "open", label = "Open", tip = "Open comments" },
						{ value = "resolved", label = "Resolved", tip = "Resolved comments" },
					},
					commit = function(v: any)
						lo.resolved:set(v == "resolved")
						fb.selected:set({})
					end,
				}),
			},
			icon_btn(L, `{p}-refresh`, "Refresh comments", "refresh", function()
				fb.load()
				if lo.refresh then
					lo.refresh()
				end
			end),
			icon_btn(L, `{p}-markers`, "Show markers on canvas", "eye", fb.toggle_markers, function(): boolean
				return fb.markers:get() ~= false
			end),
			icon_btn(L, `{p}-read-all`, "Mark all read", "message", function()
				fb.seen(nil)
			end),
			icon_btn(L, `{p}-resolve-all`, "Resolve all", "check", function()
				fb.bulk("resolve", nil)
			end),
		},
		-- Apply with AI: one mode for the bar and the rows' Apply
		ui.show(function(): boolean
			return filter() == "open" and CM.count_open(lo.list:get()) > 0
		end, ui.column {
			id = `{p}-apply`, w_full = true, gap = 6,
			Kit.seg(L, {
				value = function(): any
					return fb.mode:get()
				end,
				options = {
					{ value = "direct", label = "Apply with AI", tip = "Apply feedback to the targeted layers" },
					{ value = "copies", label = "On copies", tip = "Duplicate target Screens first, then apply feedback so you can compare" },
				},
				commit = function(v: any)
					fb.mode:set(v)
				end,
			}),
			ui.presence(function(): string
				local n = 0
				for id in fb.selected:get() do
					n += 1
				end
				return `{n}|{CM.count_open(lo.list:get())}|{fb.mode:get()}|{fb.busy:get()}`
			end, function(_: string): Node
				local sel = selected_ids()
				local open = #open_list()
				local copies = fb.mode:peek() == "copies"
				local label
				if fb.busy:peek() then
					label = "Applying…"
				elseif #sel > 0 then
					label = if copies then `Apply selected on copies ({#sel})` else `Apply selected ({#sel})`
				else
					label = if copies then `Apply all on copies ({open})` else `Apply all ({open})`
				end
				return ui.row {
					w_full = true, gap = 6, items = "center",
					Kit.button(L, { id = `{p}-apply-run`, label = label, icon = "sparkles", kind = "primary", grow = 1, h = 28, disabled = fb.busy:peek(), on_click = function()
						fb.apply(if #sel > 0 then sel else nil, nil)
					end }),
					if #sel > 0 then icon_btn(L, `{p}-select-none`, "Clear selection", "x", function()
						fb.selected:set({})
					end) else ui.div { w = 0 },
				}
			end, { w_full = true }),
		}),
	}

	return ui.column {
		id = `{p}-list`, w_full = true, grow = 1, min_h = 0,
		head,
		revisions(fb, L, p),
		ui.presence(key, function(_: string): Node
			local res = lo.resolved:peek()
			local groups = CM.groups(lo.list:peek() or {}, lo.names(), lo.first(), res)
			-- (Open shows open ones; Resolved shows resolved ones only)
			local col: any = { w_full = true, px = 8, pb = 12, gap = 2 }
			local any_row = false
			local now = os.time()
			-- newly seen unread rows: lit now, read from here on
			local fresh = {}
			for _, x in fb.state:peek().threads or {} do
				if x.unread and not lit:peek()[x.id] then
					table.insert(fresh, x.id)
				end
			end
			if #fresh > 0 then
				ui.after(0, function()
					local m = table.clone(lit:peek())
					for _, id in fresh do
						m[id] = true
					end
					lit:set(m)
					fb.seen(fresh)
				end)
			end
			for _, g in groups do
				local items = {}
				for _, t in g.items do
					if (res and t.resolved) or (not res and not t.resolved) then
						table.insert(items, t)
					end
				end
				if #items > 0 then
					any_row = true
					table.insert(col, ui.text { g.name, literal = true, px = 4, pt = 8, pb = 2, text_size = 11, weight = 600, color = L.muted, truncate = true, font = Look.UI })
				end
				for _, t in items do
					local x = fb.extra(t.id)
					local on = lo.picked() == t.id
					local unread = x.unread or lit:peek()[t.id]
					local files = #(x.files or {})
					for _, list in x.replyFiles or {} do
						files += #list
					end
					local chips: any = { w_full = true, gap = 4, items = "center", wrap = true }
					if #(t.replies or {}) > 0 then
						table.insert(chips, chip(L, "message", plural(#t.replies, "reply", "replies")))
					end
					if files > 0 then
						table.insert(chips, chip(L, "image", tostring(files)))
					end
					if x.missing then
						table.insert(chips, chip(L, "alert", if x.missing == "screen" then "Target no longer exists" else "Layer gone", L.danger))
					end
					if x.sent and not t.resolved then
						table.insert(chips, chip(L, "sparkles", if x.mode == "copies" then "Sent on copy" else "Sent to agent"))
					end
					if x.internal then
						table.insert(chips, chip(L, "lock", "Internal"))
					end
					local row: any = {
						id = `{p}-row-{t.n}`, w_full = true, px = 6, py = 6, gap = 6, rounded = 7, items = "start",
						bg = if on then L.field_active elseif unread then (UNREAD .. "14") else CLEAR,
						border = if unread and not on then 1 else 0, border_color = UNREAD .. "40",
					}
					if not res then
						table.insert(row, ui.button {
							id = `{p}-select-{t.n}`, label = `Select comment {t.n}`,
							w = 20, h = 20, p = 0, mt = 0, rounded = 5, border = 0, items = "center", justify = "center", shrink = 0,
							bg = CLEAR, hover = { bg = L.hover }, focus = { outline = 1, outline_color = L.accent },
							on_click = function()
								local m = table.clone(fb.selected:peek())
								m[t.id] = if m[t.id] then nil else true
								fb.selected:set(m)
							end,
							ui.div {
								w = 14, h = 14, rounded = 4, items = "center", justify = "center", border = 1,
								border_color = if fb.selected:peek()[t.id] then (L.chk_on or L.accent) else (L.chk_br or L.border),
								bg = if fb.selected:peek()[t.id] then (L.chk_on or L.accent) else (L.chk_off or CLEAR),
								if fb.selected:peek()[t.id] then Kit.icon("check", 10, L.chk_mark or "#FFFFFF", 2.4) else ui.div {},
							},
						})
					end
					table.insert(row, ui.button {
						id = `{p}-item-{t.n}`, label = `Comment {t.n}{if unread then ", unread" else ""}`,
						grow = 1, min_w = 0, p = 0, gap = 8, border = 0, items = "start", bg = CLEAR,
						focus = { outline = 1, outline_color = L.accent },
						on_click = function()
							if lit:peek()[t.id] then
								local m = table.clone(lit:peek())
								m[t.id] = nil
								lit:set(m)
							end
							lo.pick(t)
							fb.reveal(t)
						end,
						ui.div {
							w = 20, h = 20, shrink = 0, corners = { tl = 10, tr = 10, br = 10, bl = 2 },
							bg = if t.resolved then PIN_DONE else PIN_BG, items = "center", justify = "center",
							ui.text { tostring(t.n), text_size = 10, weight = 700, color = if t.resolved then "#FFFFFF" else PIN_FG, tabular = true },
						},
						ui.column {
							grow = 1, min_w = 0, gap = 3,
							ui.row {
								w_full = true, gap = 6, items = "center",
								ui.text { M.who(t, lo.chat_title), literal = true, text_size = 11, weight = 600, color = L.fg, truncate = true, min_w = 0, shrink = 1, font = Look.UI },
								ui.text { CM.ago(t.at, now), text_size = 11, color = L.faint, shrink = 0, font = Look.UI },
								ui.div { grow = 1 },
								if unread then ui.div { id = `{p}-unread-{t.n}`, label = "Unread", w = 8, h = 8, rounded = 4, bg = UNREAD, shrink = 0 } else ui.div { w = 0 },
							},
							ui.text { t.text, literal = true, wrap = true, w_full = true, lines = 3, text_size = 12, line_height = 17, color = L.fg, font = Look.UI },
							if #chips > 0 then ui.row(chips) else ui.div { h = 0 },
						},
					})
					local acts: any = { gap = 0, items = "center", shrink = 0 }
					if not t.resolved then
						table.insert(acts, icon_btn(L, `{p}-apply-{t.n}`, "Apply: the agent will apply this feedback to the design", "sparkles", function()
							fb.apply({ t.id }, nil)
						end))
						table.insert(acts, icon_btn(L, `{p}-resolve-{t.n}`, "Resolve", "check", function()
							fb.bulk("resolve", { t.id })
						end))
					else
						table.insert(acts, icon_btn(L, `{p}-reopen-{t.n}`, "Reopen", "undo", function()
							fb.bulk("reopen", { t.id })
						end))
					end
					table.insert(row, ui.column(acts))
					table.insert(col, ui.row(row))
				end
			end
			if not any_row then
				local open_empty = not res
				table.insert(col, Kit.empty(L, {
					icon = if open_empty then "message" else "check",
					title = if open_empty then (if #(lo.list:peek() or {}) == 0 then "No comments yet" else "No open comments") else "Nothing resolved yet",
					body = if open_empty then "Press C, then click a Screen." else nil,
				}))
			elseif res then
				table.insert(col, ui.row {
					w_full = true, pt = 8, justify = "end",
					Kit.button(L, { id = `{p}-reopen-all`, label = "Reopen all", icon = "undo", h = 26, on_click = function()
						fb.bulk("reopen", nil)
					end }),
				})
			end
			return ui.scroll { id = `{p}-scroll`, w_full = true, grow = 1, min_h = 0, ui.column(col) }
		end, { w_full = true, grow = 1, min_h = 0 }),
	}
end

-- ── a pin's card ─────────────────────────────────────────────────────────

local function thumb(fb: any, L: any, id: string, f: any, on_remove: (() -> ())?, open: any, fit: string?): Node
	return ui.div {
		id = id, shrink = 0,
		ui.button {
			id = id .. "-open", label = `Open attachment {tostring(f.name)}`, tooltip = Kit.tip(L, tostring(f.name)),
			tooltip_placement = { side = "bottom", offset = 6 },
			w = M.THUMB, h = M.THUMB, p = 0, rounded = 6, border = 1, border_color = L.border, bg = L.field, overflow = "hidden",
			focus = { outline = 1, outline_color = L.accent }, items = "center", justify = "center",
			on_click = function()
				open:set(if open:peek() == f.id then nil else f.id)
			end,
			ui.presence(function(): string
				return if fb.picture(f.key) then "pic" else "wait"
			end, function(which: string): Node
				if which == "pic" then
					return ui.image { src = fb.picture(f.key), w = M.THUMB - 2, h = M.THUMB - 2, fit = fit or "cover" }
				end
				return Kit.icon("image", 14, L.faint)
			end),
		},
		if on_remove then ui.div {
			absolute = true, right = -6, top = -6,
			ui.button {
				id = id .. "-remove", label = `Remove {tostring(f.name)}`, w = 18, h = 18, p = 0, rounded = 9, border = 1, border_color = L.border,
				bg = L.panel_solid or L.card, items = "center", justify = "center", hover = { bg = L.hover }, focus = { outline = 1, outline_color = L.accent },
				on_click = on_remove,
				Kit.icon("x", 10, L.muted),
			},
		} else ui.div { w = 0 },
	}
end

-- Extras on thread `t`'s card. `co` = the card's options (L, prefix, act…).
function M.ThreadExtra(fb: any, co: any, t: any): Node
	return ui.component(function(): Node
		local L = co.L
		local p = co.prefix
		local open = ui.use_state(nil :: string?)
		return ui.presence(function(): string
			local x = fb.extra(t.id)
			local parts = { tostring(x.unread), tostring(x.missing), tostring(open:get()), tostring(fb.pending_rev:get()), tostring(x.snapshot and x.snapshot.id), tostring(x.internal) }
			for _, f in x.files or {} do
				table.insert(parts, f.id)
			end
			for rid, list in x.replyFiles or {} do
				for _, f in list do
					table.insert(parts, rid .. f.id)
				end
			end
			return table.concat(parts, "|")
		end, function(_: string): Node
			local x = fb.extra(t.id)
			local col: any = { id = `{p}-feedback`, w_full = true, gap = 6 }
			if x.missing then
				table.insert(col, ui.row {
					w_full = true, gap = 6, items = "center",
					Kit.icon("alert", 12, L.danger or L.muted),
					text(L, if x.missing == "screen" then "Target no longer exists" else "Layer no longer exists: pinned to its Screen", { size = 11, color = L.muted, wrap = true, grow = 1 }),
				})
			end
			-- the comment's own images, the snapshot first
			local strip: any = { w_full = true, gap = 6, items = "center", wrap = true }
			local all = {}
			if x.snapshot then
				local snap = { id = x.snapshot.id, key = x.snapshot.key, name = "Target when pinned" }
				table.insert(strip, thumb(fb, L, `{p}-snapshot`, snap, nil, open, "contain"))
				all[snap.id] = snap
			end
			for i, f in x.files or {} do
				all[f.id] = f
				table.insert(strip, thumb(fb, L, `{p}-file-{i}`, f, function()
					fb.remove_file(f)
				end, open))
			end
			if #(x.files or {}) < M.MAX_FILES then
				table.insert(strip, ui.button {
					id = `{p}-add-image`, label = "Add image…", tooltip = Kit.tip(L, "Add image…"), tooltip_placement = { side = "bottom", offset = 6 },
					w = M.THUMB, h = M.THUMB, p = 0, rounded = 6, border = 1, border_color = L.border, bg = CLEAR,
					hover = { bg = L.hover }, focus = { outline = 1, outline_color = L.accent }, items = "center", justify = "center", color = L.muted,
					on_click = function()
						fb.add_images(t.id, #(x.files or {}))
					end,
					Kit.icon("plus", 14),
				})
			end
			table.insert(col, ui.row(strip))
			-- replies' images
			for _, r in t.replies or {} do
				local list = (x.replyFiles or {})[r.id]
				if list and #list > 0 then
					local rs: any = { w_full = true, gap = 6, items = "center", wrap = true, text(L, M.who(r, co.chat_title), { size = 11, color = L.faint, shrink = 0 }) }
					for i, f in list do
						all[f.id] = f
						table.insert(rs, thumb(fb, L, `{p}-reply-file-{r.id}-{i}`, f, function()
							fb.remove_file(f)
						end, open))
					end
					table.insert(col, ui.row(rs))
				end
			end
			-- an opened image, large
			local shown = open:peek() and all[open:peek()]
			if shown then
				table.insert(col, ui.column {
					id = `{p}-preview`, w_full = true, gap = 4,
					ui.presence(function(): string
						return if fb.picture(shown.key) then "pic" else "wait"
					end, function(which: string): Node
						if which == "pic" then
							return ui.image { src = fb.picture(shown.key), w_full = true, h = 160, fit = "contain", rounded = 6 }
						end
						return ui.div { w_full = true, h = 60, items = "center", justify = "center", text(L, "Loading image…", { size = 11, color = L.faint }) }
					end, { w_full = true }),
					text(L, tostring(shown.name or ""), { size = 11, color = L.faint, truncate = true, w_full = true }),
				})
			end
			-- images waiting for the next reply
			local pending = fb.pending[t.id] or {}
			table.insert(col, ui.row {
				w_full = true, gap = 4, items = "center",
				icon_btn(L, `{p}-reply-image`, "Attach images to your next reply", "image", function()
					fb.queue_reply_images(t.id)
				end),
				if #pending > 0 then chip(L, "image", plural(#pending, "image") .. " for reply") else ui.div { w = 0 },
				if #pending > 0 then icon_btn(L, `{p}-reply-image-clear`, "Discard reply images", "x", function()
					fb.pending[t.id] = nil
					fb.pending_rev:set(fb.pending_rev:peek() + 1)
				end) else ui.div { w = 0 },
				ui.div { grow = 1 },
				icon_btn(L, `{p}-visibility`, if x.internal then "Internal: team only. Click to share in reviews" else "Shared in reviews. Click to keep for the team", if x.internal then "lock" else "unlock", function()
					fb.set_internal(t, not x.internal)
				end),
				icon_btn(L, `{p}-move`, "Move pin", "move", function()
					fb.start_move(t)
				end),
				if not t.resolved then icon_btn(L, `{p}-apply-direct`, "Apply with AI", "sparkles", function()
					fb.apply({ t.id }, "direct")
				end) else ui.div { w = 0 },
				if not t.resolved then icon_btn(L, `{p}-apply-copy`, "Apply with AI on a copy", "copy", function()
					fb.apply({ t.id }, "copies")
				end) else ui.div { w = 0 },
			})
			return ui.column(col)
		end, { w_full = true })
	end)({})
end

-- ── mirrored pins on copies ──────────────────────────────────────────────

-- Whether thread `id` was sent with revision `r` (all of the Screen's
-- threads when the revision names none).
function M.in_revision(r: any, id: string): boolean
	local list = r.threads
	if type(list) ~= "table" or #list == 0 then
		return true
	end
	return table.find(list, id) ~= nil
end

-- Where thread `t`'s pin sits on revision `r`'s copy, in Canvas units: on
-- the copy of its layer (same offset inside it) while that layer is there,
-- else at the same point on the copy Screen.
function M.mirror_point(r: any, t: any, ix: any): (number, number)
	local cid = t.node and type(r.nodes) == "table" and r.nodes[t.node]
	local nb = cid and ix.by[cid]
	if nb and type(t.nx) == "number" and type(t.ny) == "number" then
		return nb.bounds[1] + t.nx, nb.bounds[2] + t.ny
	end
	local cb = ix.by[r.copy].bounds
	return cb[1] + (t.x or 0), cb[2] + (t.y or 0)
end

-- Original pins shown on their revision copy, at the mapped layer (ghost
-- markers; a click opens the original thread). `o` = { L, fb, list(),
-- index(), view(), open (state), hidden() }
function M.Mirrors(o: any): Node
	local L = o.L
	local fb = o.fb
	local marks = ui.computed(function(): { any }
		if o.hidden() then
			return {}
		end
		local v, ix = o.view(), o.index()
		if not v or not ix then
			return {}
		end
		local out = {}
		local revs = fb.state:get().revisions or {}
		for _, t in o.list() do
			if not t.resolved then
				for _, r in revs do
					if r.screen == t.screen and ix.by[r.copy] and ix.by[t.screen] and M.in_revision(r, t.id) then
						local x, y = M.mirror_point(r, t, ix)
						table.insert(out, { t = t, rid = r.rid, x = v.x + x * v.zoom, y = v.y + y * v.zoom })
					end
				end
			end
		end
		return out
	end)
	return ui.div {
		id = "feedback-mirrors", absolute = true, left = 0, top = 0, right = 0, bottom = 0, pointer_events = "none",
		ui.each(marks, function(e: any): Node
			local t = e.t
			return ui.button {
				id = `feedback-mirror-{e.rid}-{t.n}`, label = `Comment {t.n} on the copy`,
				absolute = true, left = e.x - 10, top = e.y - 20, w = 20, h = 20, p = 0,
				corners = { tl = 10, tr = 10, br = 10, bl = 2 }, border = 2, border_color = PIN_BG, bg = L.panel_solid or L.card,
				items = "center", justify = "center", focus = { outline = 0 }, opacity = 0.9,
				on_click = function()
					o.open:set(t.id)
				end,
				ui.text { tostring(t.n), text_size = 10, weight = 700, color = L.fg, tabular = true, font = Look.UI },
			}
		end, {
			key = function(e: any): string
				return `{e.rid}|{e.t.id}|{math.floor(e.x)}|{math.floor(e.y)}`
			end,
		}),
	}
end

return M
