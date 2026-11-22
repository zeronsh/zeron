local Badge = require("@self/badge")
local FadeText = require("@self/fade_text")
local SearchField = require("@self/search_field")
local Rail = require("@self/rail")
local control = require("@self/control")
local ContextMenu = require("@self/context_menu")
local ToggleButton = require("@self/toggle_button")
local git = require("@self/git")
local toolbar = require("@self/toolbar")
local locale = require("@self/locale")
local look = require("@self/look")
local material = require("@self/material")
local Text = require("@self/text")
local layout = require("@self/layout")

local M = {}

M.HEAD, M.GROUP, M.FILE, M.HUNK, M.LINE, M.FOOT = 40, 36, 30, git.HUNK_H, git.LINE_H, 36
local BLOCK_GUESS = 140

export type File = { path: string, dir: string, name: string, status: string, add: number, del: number, rev: string?, title: string? }

function M.file(path: string, status: string, add: number, del: number): File
	local dir, name = string.match(path, "^(.*)/([^/]+)$")
	return { path = path, dir = dir or "", name = name or path, status = status, add = add, del = del }
end

function M.totals(files: { File }): { files: number, folders: number, add: number, del: number }
	local dirs: { [string]: boolean } = {}
	local folders, add, del = 0, 0, 0
	for _, f in files do
		if not dirs[f.dir] then
			dirs[f.dir] = true
			folders += 1
		end
		add += f.add
		del += f.del
	end
	return { files = #files, folders = folders, add = add, del = del }
end

function M.count(n: number): string
	local s = tostring(n)
	return (string.gsub(string.reverse(s), "(%d%d%d)", "%1,"):reverse():gsub("^,", ""))
end

export type Row = { key: string, kind: string, h: number, file: File?, dir: string?, index: number?, lkey: string?, label: string?, path: string?, entry: string?, split: boolean?, wrap: boolean? }

export type ListProps = {
	files: { File } | () -> { File },
	narrow: boolean?,
	bare: boolean?,
	columns: number?,
	filter: State<string>?,
	folded: State<{ [string]: boolean }>?,
	open: State<{ [string]: boolean }>?,
	chosen: State<string>?,
	on_choose: ((f: File) -> ())?,
	box: ((f: File) -> Node?)?,
	lines: ((f: File) -> { git.Line }?)?,
	foot: ((f: File) -> Node?)?,
	foot_when: ((f: File) -> boolean)?,
	after: ((path: string, key: string) -> { git.Block }?)?,
	on_comment: ((path: string, key: string, line: git.Line, range: { git.Line }?) -> ())?,
	ranges: boolean?,
	marks: ((path: string, key: string) -> string?)?,
	reveal: any?,
	offset: State<number>?,
	ref: any?,
	on_frame: ((el: any) -> ())?,
	id: string?,
	row_class: string?,
	menu: ((f: File) -> { ContextMenu.Entry }?)?,
	trail: ((f: File) -> Node?)?,
	split: State<boolean>?,
	wrap: State<boolean>?,
}

local function files_of(files: { File } | () -> { File }): { File }
	return if type(files) == "function" then files() else files
end

local function fkey(f: File): string
	return if f.rev then `{f.path}@{f.rev}` else f.path
end

-- A file row with a control (`trail`) that shows while the pointer is on
-- the row, just before its counts: it takes no room of its own, so the
-- counts keep the column the folders' end on.
local Trailed = ui.component(function(props: { file: File, check: Node?, label: string?, h: number, trail: Node }): Node
	local over = ui.use_state(false)
	return ui.div {
		w_full = true,
		on_hover = function(inside: boolean)
			over:set(inside)
		end,
		git.file_row(props.file, props.check, props.label, {
			h = props.h,
			before_stat = ui.div {
				relative = true,
				w = 0,
				h = "$zeron.icon_button.sm",
				shrink = 0,
				ui.div {
					absolute = true,
					top = 0,
					right = 0,
					opacity = function(): number
						return if over:get() then 1 else 0
					end,
					props.trail,
				},
			},
		}),
	}
end)

local GroupRow = ui.component(function(props: { dir: string, n: number, folded: State<{ [string]: boolean }> }): Node
	local dir, n, folded = props.dir, props.n, props.folded
	local over = ui.use_state(false)
	local shown = if dir == "" then "/" else dir
	return ui.row {
		w_full = true,
		h = M.GROUP,
		px = "$space.3",
		gap = "$space.2",
		items = "center",
		cursor = "pointer",
		role = "button",
		label = `{shown}, {n} files`,
		expanded = function(): boolean
			return not folded:get()[dir]
		end,
		on_hover = function(inside: boolean)
			over:set(inside)
		end,
		on_click = function()
			local now = table.clone(folded:peek())
			now[dir] = if now[dir] then nil else true
			folded:set(now)
		end,
		git.chevron(function(): number
			return if folded:get()[dir] then -90 else 0
		end),
		FadeText {
			shown,
			style = "caption_strong",
			grow = 1,
			color = function(): string
				return if over:get() then "$text.secondary" else "$text.tertiary"
			end,
		},
		Text { tostring(n), style = "footnote", tone = "tertiary", shrink = 0, tabular = true },
	}
end)

local function group_row(dir: string, n: number, folded: State<{ [string]: boolean }>): Node
	return GroupRow { dir = dir, n = n, folded = folded }
end

local List = ui.component(function(props: ListProps): Node
	local filter = props.filter or ui.use_state("")
	local folded = props.folded or ui.use_state({} :: { [string]: boolean })
	local open = props.open
	local narrow = props.narrow == true
	local bare = props.bare == true
	local one_column = if props.columns then props.columns == 1 else narrow
	local offset = props.offset or ui.use_state(0)
	local span = ui.use_state(nil :: { entry: string, path: string, from: number, to: number }?)
	local drag_tag = `{props.id or "changes-list"}:range`
	local split = props.split or git.prefs.split
	local wrap = props.wrap or git.prefs.wrap
	local id = props.id or "changes-list"
	-- The room between a row's wash and the card's edge over the first
	-- row and under the last: the list's gap, as between the washes, so
	-- with the wash's own inset the room is the sides' (README rule 6).
	local gap = (ui.theme.get("zeron.list.gap") :: number)
	-- Blocks measure themselves; the list takes the height it last saw.
	local measured: { [string]: number } = {}
	local remeasure = ui.use_state(0)
	local seen = ui.use_state(0)
	local view_w = ui.use_state(0)
	local across = ui.use_state(0)
	local hovered = ui.use_state(false)
	local code_w = ui.use_state(0)
	local function content_w(): number
		return math.max(view_w:get(), if wrap:get() then 0 else code_w:get())
	end
	ui.effect(function()
		local limit = math.max(0, content_w() - view_w:get())
		if across:peek() > limit then
			across:set(limit)
		end
	end)
	type Width = { font: string, size: number, small: number, code: number, hunk: number }
	local widths: { [{ git.Line }]: Width } = setmetatable({}, { __mode = "k" })
	local file_lines: { [string]: { git.Line } } = {}
	local file_pairs: { [string]: { git.Pair } } = {}
	local files_by: { [string]: File } = {}
	local row_of: { [string]: Row } = {}
	type DupFile = { ref: File, base: string, lines: { git.Line }?, fk: string }
	local dup_gen = 0
	local prev_dup: { DupFile }? = nil
	local rows = ui.computed(function(): { Row }
		local q = string.lower(filter:get())
		local fold = folded:get()
		local opened = if open then open:get() else {}
		local out: { Row } = {}
		file_lines, file_pairs, files_by, row_of = {}, {}, {}, {}
		local shown: { File } = {}
		for _, f in files_of(props.files) do
			if bare or q == "" or string.find(string.lower(f.path), q, 1, true) then
				table.insert(shown, f)
			end
		end
		local counts: { [string]: number } = {}
		local base_counts: { [string]: number } = {}
		local has_dup = false
		for _, f in shown do
			counts[f.dir] = (counts[f.dir] or 0) + 1
			local bk = fkey(f)
			local n = (base_counts[bk] or 0) + 1
			base_counts[bk] = n
			if n > 1 then
				has_dup = true
			end
		end
		local order: { string } = {}
		local by_dir: { [string]: { File } } = {}
		for _, f in shown do
			if not by_dir[f.dir] then
				by_dir[f.dir] = {}
				table.insert(order, f.dir)
			end
			table.insert(by_dir[f.dir], f)
		end
		local grouped = #order > 1 and not bare
		local prev_by_ref: { [File]: { number } }? = nil
		local prev_used: { [number]: boolean }? = nil
		local cur_ref_count: { [File]: number }? = nil
		local prev = prev_dup
		if has_dup and prev and #prev > 0 then
			local by_r: { [File]: { number } } = {}
			for pi = 1, #prev do
				local r = prev[pi].ref
				local list = by_r[r]
				if not list then
					list = {}
					by_r[r] = list
				end
				table.insert(list, pi)
			end
			local cur_r: { [File]: number } = {}
			for _, f in shown do
				if base_counts[fkey(f)] > 1 then
					cur_r[f] = (cur_r[f] or 0) + 1
				end
			end
			prev_by_ref = by_r
			prev_used = {}
			cur_ref_count = cur_r
		end
		local next_dup: { DupFile }? = if has_dup then {} else nil
		for _, dir in order do
			if grouped then
				table.insert(out, { key = `g:{dir}`, kind = "group", h = M.GROUP, dir = dir, index = counts[dir] })
			end
			if grouped and fold[dir] then
				continue
			end
			for _, f in by_dir[dir] do
				local base_fk = fkey(f)
				local want_lines = bare or (narrow and opened[f.path])
				local lines: { git.Line }? = if want_lines then (if props.lines then props.lines(f) or {} else {}) else nil
				local fk = base_fk
				if base_counts[base_fk] > 1 then
					local reused: string? = nil
					if prev and prev_by_ref and prev_used and cur_ref_count then
						local list = prev_by_ref[f]
						if list and #list == 1 and cur_ref_count[f] == 1 then
							local pi = list[1]
							local e = prev[pi]
							if not prev_used[pi] and e.base == base_fk and e.lines == lines and files_by[e.fk] == nil and base_counts[e.fk] == nil then
								prev_used[pi] = true
								reused = e.fk
							end
						end
					end
					if reused then
						fk = reused
					else
						repeat
							dup_gen += 1
							fk = `{base_fk}\0d:{dup_gen}`
						until files_by[fk] == nil and base_counts[fk] == nil
					end
					if next_dup then
						table.insert(next_dup, { ref = f, base = base_fk, lines = lines, fk = fk })
					end
				end
				files_by[fk] = f
				if not bare then
					table.insert(out, { key = `f:{fk}`, kind = "file", h = M.FILE, file = f, entry = fk, label = if grouped then f.name else (f.title or f.path) })
				end
				if want_lines and lines then
					file_lines[fk] = lines
					if bare then
						table.insert(out, { key = `t:{fk}`, kind = "pad", h = ui.theme.get("space.1") :: number })
					end
					local wrapped = wrap:get()
					local w = if wrapped then ":w" else ""
					local function blocks_after(l: git.Line)
						local lkey = git.line_key(l)
						local after = props.after
						local blocks = if after then after(f.path, lkey) else nil
						for n, b in blocks or {} do
							local key = `b:{fk}:{lkey}:{n}:{b.kind}`
							table.insert(out, { key = key, kind = "block", h = BLOCK_GUESS, path = f.path, entry = fk, index = n, lkey = lkey })
						end
					end
					if split:get() then
						local pairs = git.pairs(lines)
						file_pairs[fk] = pairs
						for i, p in pairs do
							if p.hunk then
								table.insert(out, { key = `h:{fk}:s{i}`, kind = "hunk", h = M.HUNK, path = f.path, entry = fk, index = i, split = true })
							else
								local key = `p:{fk}:{i}{w}`
								table.insert(out, { key = key, kind = "pair", h = M.LINE, path = f.path, entry = fk, index = i, wrap = wrapped })
								if p.left and p.left ~= p.right then
									blocks_after(p.left)
								end
								if p.right then
									blocks_after(p.right)
								end
							end
						end
					else
						for i, l in lines do
							if l.kind == "hunk" then
								table.insert(out, { key = `h:{fk}:{i}`, kind = "hunk", h = M.HUNK, path = f.path, entry = fk, index = i })
							else
								local key = `l:{fk}:{i}{w}`
								table.insert(out, { key = key, kind = "line", h = M.LINE, path = f.path, entry = fk, index = i, wrap = wrapped })
								blocks_after(l)
							end
						end
					end
					if props.foot and (not props.foot_when or props.foot_when(f)) then
						table.insert(out, { key = `e:{fk}`, kind = "foot", h = M.FOOT, path = f.path, entry = fk })
					end
				end
			end
		end
		prev_dup = if next_dup and #next_dup > 0 then next_dup else nil
		if #out > 0 and out[1].kind == "file" then
			table.insert(out, 1, { key = "pad:top", kind = "pad", h = gap })
		end
		if #out > 0 and out[#out].kind == "file" then
			table.insert(out, { key = "pad:bottom", kind = "pad", h = gap })
		end
		for _, r in out do
			if row_of[r.key] ~= nil then
				local base, n = r.key, 2
				while row_of[`{base}\0{n}`] ~= nil do
					n += 1
				end
				r.key = `{base}\0{n}`
			end
			row_of[r.key] = r
		end
		for k in measured do
			if row_of[k] == nil then
				measured[k] = nil
			end
		end
		return out
	end)
	local heights = ui.computed(function(): { number }
		remeasure:get()
		local hs: { number } = {}
		for i, r in rows:get() do
			hs[i] = measured[r.key] or r.h
		end
		return hs
	end)
	local total = ui.computed(function(): number
		local sum = 0
		for _, h in heights:get() do
			sum += h
		end
		return sum
	end)
	local sticky = ui.computed(function(): { number }
		local out: { number } = {}
		if bare or not narrow or not open then
			return out
		end
		local opened = open:get()
		for i, r in rows:get() do
			if r.kind == "file" and opened[(r.file :: File).path] then
				table.insert(out, i)
			end
		end
		return out
	end)
	local inset = git.gutter(one_column)
	local file_tops = ui.computed(function(): { [string]: number }
		local tops: { [string]: number } = {}
		local hs = heights:get()
		local y = 0
		for i, r in rows:get() do
			if r.kind == "file" then
				tops[r.entry or (r.file :: File).path] = y
			end
			y += hs[i] or r.h
		end
		return tops
	end)
	local function build(key: string): Node
		rows:peek()
		local r = row_of[key]
		if not r then
			return ui.div { h = M.LINE }
		end
		if r.kind == "pad" then
			return ui.div { w_full = true, h = r.h }
		elseif r.kind == "group" then
			return group_row(r.dir :: string, r.index or 0, folded)
		elseif r.kind == "file" then
			local f = r.file :: File
			local function slot(node: Node): Node
				if bare or not narrow or not open then
					return node
				end
				local function pinned(): boolean
					local top = file_tops:get()[r.entry or f.path]
					return open:get()[f.path] == true and top ~= nil and offset:get() > top
				end
				local function radius(): any
					return ui.raw(control.nest(git.RADIUS, git.EDGE, "$space.1"), "the card's radius minus its border and the header's inset")
				end
				return ui.div {
					w_full = true,
					h = M.FILE,
					px = "$space.1",
					ui.div {
						w_full = true,
						h = M.FILE,
						relative = true,
						rounded = radius,
						overflow = "hidden",
						bg = function(): string
							return if pinned() then (if material.see_through() then "$zeron.diff.sticky.tint" else "$zeron.diff.sticky.solid") else "transparent"
						end,
						backdrop_blur = function(): any
							return if pinned() and material.see_through() then "$zeron.diff.sticky.blur" else 0
						end,
						ui.div {
							absolute = true,
							top = 0,
							h = M.FILE,
							left = function(): any
								return ui.raw(-((ui.theme.get("space.1") :: number?) or 4), "cancel the glass inset so the file text keeps its column")
							end,
							right = function(): any
								return ui.raw(-((ui.theme.get("space.1") :: number?) or 4), "keep the original row width inside the inset glass")
							end,
							node,
						},
					},
				}
			end
			local check = if props.box then props.box(f) else nil
			local trail = if props.trail then props.trail(f) else nil
			local row = if trail
				then Trailed { file = f, check = check, label = r.label, h = M.FILE, trail = trail }
				else git.file_row(f, check, r.label, { h = M.FILE })
			local function with_menu(node: Node): Node
				local menu = props.menu
				if not menu then
					return node
				end
				return ContextMenu {
					label = f.path,
					ring = "$radius.sm",
					w_full = true,
					items = function()
						return menu(f)
					end,
					node,
				}
			end
			if narrow then
				local is_open = function(): boolean
					return (open and open:get()[f.path]) == true
				end
				return slot(with_menu(git.selectable(ui.row {
					w_full = true,
					h = M.FILE,
					items = "center",
					ui.div { grow = 1, min_w = 0, row },
					ui.div {
						shrink = 0,
						pr = "$space.3",
						git.chevron(function(): number
							return if is_open() then 180 else 0
						end),
					},
				}, function(): boolean
					return false
				end, f.path, function()
					if open then
						local now = table.clone(open:peek())
						now[f.path] = if now[f.path] then nil else true
						open:set(now)
					end
				end, props.row_class)))
			end
			local chosen = props.chosen
			return slot(with_menu(git.selectable(row, function(): boolean
				return chosen ~= nil and chosen:get() == f.path
			end, f.path, function()
				if props.on_choose then
					props.on_choose(f)
				end
			end, props.row_class)))
		elseif r.kind == "hunk" then
			local entry = r.entry or r.path or ""
			local pair = if r.split then (file_pairs[entry] or {})[r.index or 0] else nil
			local line = if r.split then (if pair then pair.hunk else nil) else (file_lines[entry] or {})[r.index or 0]
			if not line then
				return ui.div { h = M.HUNK }
			end
			return git.hunk_row(line :: git.Line)
		elseif r.kind == "line" or r.kind == "pair" then
			local entry = r.entry or r.path or ""
			local f = files_by[entry]
			local lines: { git.Line } = file_lines[entry] or {}
			local pair: git.Pair? = if r.kind == "pair" then (file_pairs[entry] or {})[r.index or 0] else nil
			local own: git.Line? = if r.kind == "line" then lines[r.index or 0] else nil
			if not f or (r.kind == "pair" and not pair) or (r.kind == "line" and not own) then
				return ui.div { h = M.LINE }
			end
			local hl = git.highlight(lines, f.path)
			local wrapped = r.wrap == true
			local target: git.Line? = nil
			local at: number? = nil
			if r.kind == "pair" then
				local p = pair :: git.Pair
				target, at = p.right or p.left, if p.right then p.ri else p.li
			else
				target, at = own, r.index
			end
			local function mark(): string?
				local now = span:get()
				if now and at and now.entry == entry and now.path == f.path and at >= math.min(now.from, now.to) and at <= math.max(now.from, now.to) then
					return "lit"
				end
				return if props.marks and target then props.marks(f.path, git.line_key(target)) else nil
			end
			local slot_extra: { [string]: any }? = nil
			local row_extra: { [string]: any }? = nil
			if props.ranges and props.on_comment and target and at then
				local from = at
				slot_extra = {
					on_drag = function(): any
						span:set({ entry = entry, path = f.path, from = from, to = from })
						return { tag = drag_tag, entry = entry, path = f.path, at = from }
					end,
					drag_preview = function(): Node
						return ui.div { w = 1, h = 1 }
					end,
					on_drag_end = function(_payload: any, accepted: boolean)
						if not accepted then
							span:set(nil)
						end
					end,
				}
				row_extra = {
					drop_when = function(payload: any): boolean
						return type(payload) == "table" and payload.tag == drag_tag and payload.entry == entry and payload.path == f.path
					end,
					on_drag_over = function(payload: any)
						local now = span:peek()
						if not now or now.entry ~= entry or now.to ~= from then
							span:set({ entry = entry, path = f.path, from = payload.at, to = from })
						end
					end,
					on_drop = function(payload: any)
						span:set(nil)
						local lo, hi = math.min(payload.at, from), math.max(payload.at, from)
						local range: { git.Line } = {}
						for i = lo, hi do
							local l = lines[i]
							if l and l.kind ~= "hunk" then
								table.insert(range, l)
							end
						end
						local last = range[#range]
						if last then
							(props.on_comment :: any)(f.path, git.line_key(last), last, if #range > 1 then range else nil)
						end
					end,
				}
			end
			local marked = if props.marks or props.ranges then mark else nil
			local node: Node
			if r.kind == "pair" then
				local p = pair :: git.Pair
				node = git.SplitLine {
					pair = p,
					left_runs = if hl and p.li then hl[p.li] else nil,
					right_runs = if hl and p.ri then hl[p.ri] else nil,
					wrap = wrapped,
					on_comment = if props.on_comment and p.right
						then function()
							(props.on_comment :: any)(f.path, git.line_key(p.right :: git.Line), p.right)
						end
						else nil,
					mark = marked,
					slot = slot_extra,
					row = row_extra,
				}
			else
				local l = own :: git.Line
				node = git.DiffLine {
					line = l,
					narrow = one_column,
					runs = if hl then hl[r.index or 0] else nil,
					wrap = wrapped,
					on_comment = if props.on_comment
						then function()
							(props.on_comment :: any)(f.path, git.line_key(l), l)
						end
						else nil,
					mark = marked,
					slot = slot_extra,
					row = row_extra,
				}
			end
			if not wrapped then
				return node
			end
			return ui.div {
				w_full = true,
				on_resize = function(size)
					if row_of[key] == nil then
						return
					end
					if math.abs((measured[key] or M.LINE) - size.h) > 0.5 then
						measured[key] = size.h
						remeasure:set(remeasure:peek() + 1)
					end
				end,
				node,
			}
		elseif r.kind == "foot" then
			local f = files_by[r.entry or r.path or ""]
			if not f then
				return ui.div { h = M.FOOT }
			end
			return ui.row {
				w_full = true,
				h = M.FOOT,
				items = "center",
				pl = ui.raw(inset, "where the code's text starts, past its gutter"),
				pr = "$space.3",
				if props.foot then props.foot(f) else nil,
			}
		end
		local path = r.path :: string
		local blocks = if props.after then props.after(path, r.lkey :: string) else nil
		local b = if blocks then blocks[r.index or 1] else nil
		if not b then
			return ui.div { h = M.LINE }
		end
		return ui.div {
			w_full = true,
			on_resize = function(size)
				if row_of[key] == nil then
					return
				end
				if math.abs((measured[key] or 0) - size.h) > 0.5 then
					measured[key] = size.h
					remeasure:set(remeasure:peek() + 1)
				end
			end,
			b.build({ inset = inset, joined = (r.index or 1) > 1, reveal = props.reveal }),
		}
	end
	return ui.div {
		id = id,
		on_hover = function(inside: boolean) hovered:set(inside) end,
		w_full = true,
		grow = 1,
		min_h = 0,
		relative = true,
		on_resize = function(size, el)
			if math.abs(seen:peek() - size.h) >= 0.5 then
				seen:set(size.h)
			end
			if math.abs(view_w:peek() - size.w) >= 0.5 then
				view_w:set(size.w)
			end
			if props.on_frame then
				props.on_frame(el)
			end
		end,
		ui.scroll_x {
			id = `{id}-horizontal`,
			offset = across,
			w_full = true,
			h_full = true,
			ui.list {
				ref = props.ref,
				w = content_w,
				shrink = 0,
				h_full = true,
				offset = offset,
				-- (Its foot alone: a sticky heading stands at its top edge.)
				fade = function(): { number }
					local all = 0
					for _, h in heights:get() do
						all += h
					end
					return { 0, math.clamp(all - seen:get() - offset:get(), 0, control.SCROLL_FADE) }
				end,
				overscan = 6,
				heights = function(): { number }
					return heights:get()
				end,
				sticky = function(): { number }
					return sticky:get()
				end,
				key = function(i: number): string
					local r = rows:get()[i]
					return if r then r.key else `none:{i}`
				end,
				row = function(key: string): Node
					local node = build(key)
					local r = row_of[key]
					if r and (r.kind == "line" or r.kind == "pair" or r.kind == "hunk") then
						return node
					end
					return ui.div {
						w = function(): number return view_w:get() end,
						x = function(): number return across:get() end,
						node,
					}
				end,
				row_text = function(i: number): string
					local r = rows:peek()[i]
					if r and r.kind == "line" then
						local l = (file_lines[r.entry or r.path or ""] or {})[r.index or 0]
						return if l then l.text else ""
					end
					return if r and r.file then r.file.path elseif r and r.path then r.path elseif r and r.dir then r.dir else ""
				end,
			},
		},
		ui.canvas {
			absolute = true, top = 0, left = 0, w = 1, h = 1, pointer_events = "none", aria_hidden = true,
			draw = function(c)
				rows:get()
				local font = look.code_family()
				local size = ui.theme.get("font.size.sm") :: number
				local small = ui.theme.get("font.size.xs") :: number
				local pad = ui.theme.get("space.3") :: number
				local max_code, max_hunk = 0, 0
				for _, lines in file_lines do
					local cached = widths[lines]
					if not cached or cached.font ~= font or cached.size ~= size or cached.small ~= small then
						local code, hunk = 0, 0
						for _, l in lines do
							if l.kind == "hunk" then
								local w = c:measure_text(l.text, { font = font, size = small })
								hunk = math.max(hunk, w)
							else
								local w = c:measure_text(git.expand(l.text), { font = font, size = size })
								code = math.max(code, w)
							end
						end
						cached = { font = font, size = size, small = small, code = code, hunk = hunk }
						widths[lines] = cached
					end
					max_code = math.max(max_code, cached.code)
					max_hunk = math.max(max_hunk, cached.hunk + 3 * pad)
				end
				local width = if wrap:get() then 0 else math.ceil(math.max(max_hunk,
					if split:get() then 2 * (git.gutter(true) + max_code + pad) + 1
					else git.gutter(one_column) + max_code + pad))
				if width ~= code_w:peek() then
					ui.after(0, function() code_w:set(width) end)
				end
			end,
		},
		Rail {
			id = `{id}-horizontal-rail`, horizontal = true,
			offset = across, extent = content_w, view = view_w,
			hint = function(): boolean return hovered:get() end,
		},
		Rail { id = if props.id then `{props.id}-rail` else "changes-rail", offset = offset, extent = total, view = seen },
	}
end)

function M.list(props: ListProps): Node
	return List(props)
end

export type Panel = ListProps & {
	filter: State<string>,
	lead: Node?,
	extra: (string | () -> string)?,
}

function M.panel(props: Panel): Node
	local totals = ui.computed(function(): { files: number, folders: number, add: number, del: number }
		return M.totals(files_of(props.files))
	end)
	local function all(): string
		local t = totals:get()
		local args = { count = M.count(t.files), n = t.files, folders = tostring(t.folders) }
		return if t.folders > 1 then locale.s("ds.git_changes.files_in_folders", args) else locale.s("ds.git_changes.files", args)
	end
	local function what(): string
		local q = string.lower(props.filter:get())
		if q == "" then
			return all()
		end
		local n = 0
		for _, f in files_of(props.files) do
			if string.find(string.lower(f.path), q, 1, true) then
				n += 1
			end
		end
		return locale.s("ds.git_changes.files_match", { n = M.count(n), total = M.count(totals:get().files) })
	end
	local head = toolbar.Toolbar {
		look = "bar",
		roving = false,
		-- (Its own line under it, as the filter's: `rule` below.)
		rule = false,
		h = M.HEAD,
		inset_start = "$space.3",
		-- (Its trailing controls end where every card head's do.)
		inset_end = git.HEAD_END,
		props.lead,
		FadeText {
			function(): string
				local e = props.extra
				local extra = if type(e) == "function" then e() else e
				local w = what()
				return if extra and extra ~= "" then `{w} · {extra}` else w
			end,
			style = "caption_strong",
			grow = 1,
			color = "$text.secondary",
		},
		ui.presence(function(): string
			local t = totals:get()
			return `{t.add}/{t.del}`
		end, function(): Node
			local t = totals:peek()
			return Badge.DiffStat { added = t.add, removed = t.del }
		end, { shrink = 0 }),
		-- How the diffs read: side by side, long lines wrapped.
		toolbar.Group {
			label = locale.t("ds.git_changes.view"),
			gap = git.HEAD_GAP,
			box = { id = "diff-view" },
			ToggleButton { on = props.split or git.prefs.split, icon = "split-columns", label = locale.s("ds.git.split"), size = "md" },
			ToggleButton { on = props.wrap or git.prefs.wrap, icon = "wrap-text", label = locale.s("ds.git.wrap"), size = "md" },
		},
	}
	local function rule(): Node
		return layout.Divider { ink = "$zeron.settings.rule" }
	end
	local filter = ui.div {
		w_full = true,
		shrink = 0,
		p = "$space.1",
		theme = { radius = { md = control.nest(git.RADIUS, git.EDGE, "$space.1") } },
		SearchField { value = props.filter, placeholder = locale.t("ds.git_changes.filter"), size = "sm", quiet = true, w_full = true },
	}
	return ui.column {
		w_full = true,
		grow = 1,
		min_h = 0,
		rounded = git.RADIUS,
		bg = "$zeron.settings.card",
		border = git.EDGE,
		border_color = "$zeron.settings.edge",
		overflow = "hidden",
		head,
		rule(),
		filter,
		rule(),
		M.list(props),
	}
end

return M
