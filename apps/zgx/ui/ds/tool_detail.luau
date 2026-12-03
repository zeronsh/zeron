local locale = require("@self/locale")
local FoldButton = require("@self/fold_button")

local M = {}

export type Line = { kind: string, old: number?, new: number?, text: string }
export type Diff = { kind: "diff", path: string?, lines: { Line }, added: number?, removed: number?, more: number? }
export type Output = { kind: "output", lines: { string }, more: number? }
export type Stat = { path: string, added: number, removed: number }
export type Tool = {
	id: string,
	output: string?,
	exit_code: number?,
	output_truncated: boolean?,
	output_lines: number?,
	chat: string?,
	execution_key: string?,
	failed: boolean?,
	output_ref: string?,
	output_bytes: number?,
	diff_ref: string?,
	stats: { Stat }?,
	diff: Diff?,
}
export type Clean = { lines: { string }, earlier: boolean, exit_code: number? }
type Blob = { state: "loading" | "ready" | "failed", value: any?, order: number?, error: string? }

M.FOLD_LINES = 10
M.KEEP_BYTES = 32 * 1024
M.KEEP_LINES = 400
local LINE_CHARS = 2000
local TAB = 8
local FADE_LINES = 1.5
local LINE = 20
local NUM, SIGN = 36, 16

local BLOBS = ui.state("tool_blobs", {} :: { [string]: Blob })
local WHOLE_OUTPUTS = ui.state("tool_whole_outputs", {} :: { [string]: Blob })
local OUTPUT_OPEN = ui.state("tool_output_open", {} :: { [string]: boolean })
local asked = 0

M.fetch = function(blob_ref: string): any
	return ui.call("chat.tool_blob", { ref = blob_ref })
end

M.fetch_output = function(chat: string, id: string, execution_key: string?): any
	return ui.call("chat.tool_output", { chat = chat, id = id, execution_key = execution_key })
end

local function put(store: State<{ [string]: Blob }>, key: string, blob: Blob)
	local now = table.clone(store:peek())
	now[key] = blob
	store:set(now)
end

local function word(err: any): string
	return if type(err) == "table" and err.message then tostring(err.message) else tostring(err)
end

local function normalize_lines(raw: any): { string }
	if type(raw) ~= "table" then
		return {}
	end
	local indices: { number } = {}
	for k in raw do
		if type(k) == "number" and k >= 1 and k == math.floor(k) and k < math.huge then
			table.insert(indices, k)
		end
	end
	table.sort(indices)
	local out: { string } = {}
	for _, i in indices do
		local line = raw[i]
		if line ~= nil then
			table.insert(out, if type(line) == "string" then line else tostring(line))
		end
	end
	return out
end

local function is_dense_strings(raw: any): boolean
	if type(raw) ~= "table" then
		return false
	end
	local n = #raw
	local count = 0
	for k, v in raw do
		count += 1
		if type(k) ~= "number" or k < 1 or k > n or k ~= math.floor(k) or type(v) ~= "string" then
			return false
		end
	end
	return count == n
end

local function normalize_blob(value: any): any
	if type(value) ~= "table" or value.kind == "diff" or type(value.lines) ~= "table" then
		return value
	end
	if is_dense_strings(value.lines) then
		return value
	end
	local copy = table.clone(value)
	copy.lines = normalize_lines(value.lines)
	return copy
end

local function request_in(store: State<{ [string]: Blob }>, key: string, fetch: () -> any, normalize: boolean)
	asked += 1
	local was = store:peek()[key]
	if was and was.state == "ready" then
		put(store, key, { state = "ready", value = was.value, order = asked })
		return
	end
	if was and was.state == "loading" then
		return
	end
	local order = asked
	put(store, key, { state = "loading", order = order })
	local ok, promise = pcall(fetch)
	if not ok or not promise then
		put(store, key, { state = "failed", order = order, error = if ok then nil else word(promise) })
		return
	end
	promise:after(function(value: any)
		local ready = if normalize then normalize_blob(value) else value
		put(store, key, if type(ready) == "table" then { state = "ready", value = ready, order = order } else { state = "failed", order = order })
	end, function(err: any)
		put(store, key, { state = "failed", order = order, error = word(err) })
	end)
end

local function tuple_part(s: string?): string
	if type(s) == "string" then
		return `1:{#s}:{s}`
	end
	return "0:"
end

local function whole_key_parts(chat: string, id: string, execution_key: string?): string
	local exec_key = if type(execution_key) == "string" and execution_key ~= "" then execution_key else nil
	return `output:{tuple_part(chat)}|{tuple_part(id)}|{tuple_part(exec_key)}`
end

local function request_blob(blob_ref: string)
	request_in(BLOBS, blob_ref, function(): any
		return M.fetch(blob_ref)
	end, true)
end

local function request_whole(chat: string, id: string, execution_key: string?)
	local exec_key = if type(execution_key) == "string" and execution_key ~= "" then execution_key else nil
	request_in(WHOLE_OUTPUTS, whole_key_parts(chat, id, exec_key), function(): any
		return M.fetch_output(chat, id, exec_key)
	end, false)
end

local function kb(bytes: number): string
	return if bytes < 1024 then `{bytes} B` else `{math.ceil(bytes / 1024)} KB`
end

local function shown_ref(t: Tool, blobs: { [string]: Blob }): string?
	local best: string? = nil
	local best_order = -1
	for _, r in { t.diff_ref, t.output_ref } do
		local b = r and blobs[r]
		if r and b and b.state == "ready" and (b.order or 0) > best_order then
			best, best_order = r, b.order or 0
		end
	end
	return best
end

local function fetches_output(t: Tool): boolean
	return t.output_ref ~= nil and t.diff_ref == nil and t.diff == nil and not (t.stats and #t.stats > 0)
end

local function tail(text: string): (string, boolean)
	if #text <= M.KEEP_BYTES then
		return text, false
	end
	local s = string.sub(text, #text - M.KEEP_BYTES + 1)
	local nl = string.find(s, "\n", 1, true)
	if nl and nl < #s then
		return string.sub(s, nl + 1), true
	end
	local i = 1
	while i <= #s and bit32.band(string.byte(s, i), 0xC0) == 0x80 do
		i += 1
	end
	return string.sub(s, i), true
end

local function strip_escapes(s: string): string
	if not string.find(s, "\27", 1, true) then
		return s
	end
	s = string.gsub(s, "\27%][^\7\27]*\7", "")
	s = string.gsub(s, "\27%][^\7\27]*\27\\", "")
	s = string.gsub(s, "\27%[[\48-\63]*[\32-\47]*[\64-\126]", "")
	s = string.gsub(s, "\27[%(%)][%w]", "")
	s = string.gsub(s, "\27[\64-\95]", "")
	s = string.gsub(s, "\27", "")
	return s
end

local function width(s: string): number
	return utf8.len(s) or #s
end

local function expand_tabs(line: string): string
	if not string.find(line, "\t", 1, true) then
		return line
	end
	local parts = string.split(line, "\t")
	local out = parts[1]
	local col = width(out)
	for i = 2, #parts do
		local pad = TAB - col % TAB
		out ..= string.rep(" ", pad) .. parts[i]
		col += pad + width(parts[i])
	end
	return out
end

local function cut(line: string): string
	if #line <= LINE_CHARS then
		return line
	end
	local ok, at = pcall(utf8.offset, line, LINE_CHARS + 1)
	if ok and at then
		return string.sub(line, 1, at - 1) .. "…"
	end
	return line
end

local function blank(line: string): boolean
	return string.match(line, "^%s*$") ~= nil
end

local function join_lines(lines: any, limit: number?): string
	if type(lines) ~= "table" then
		return ""
	end
	local count = #lines
	if limit and limit < count then
		count = limit
	end
	if count <= 0 then
		return ""
	end
	local dense = true
	for i = 1, count do
		if type(lines[i]) ~= "string" then
			dense = false
			break
		end
	end
	if dense then
		return table.concat(lines, "\n", 1, count)
	end
	local parts: { string } = {}
	for i = 1, count do
		local line = lines[i]
		if line ~= nil then
			table.insert(parts, if type(line) == "string" then line else tostring(line))
		end
	end
	return table.concat(parts, "\n")
end

function M.clean(text: string): Clean
	if type(text) ~= "string" then
		return { lines = {}, earlier = false, exit_code = nil }
	end
	local kept, earlier = tail(text)
	kept = strip_escapes(kept)
	local lines: { string } = {}
	for _, raw in string.split(kept, "\n") do
		local l = raw
		if string.find(l, "\r", 1, true) then
			local parts = string.split(l, "\r")
			l = ""
			for i = #parts, 1, -1 do
				if parts[i] ~= "" then
					l = parts[i]
					break
				end
			end
		end
		l = (string.gsub(l, "[\0-\8\11\12\14-\31\127]", ""))
		table.insert(lines, cut(expand_tabs(l)))
	end
	while #lines > 0 and blank(lines[#lines]) do
		table.remove(lines)
	end
	local first = 1
	while first <= #lines and blank(lines[first]) do
		first += 1
	end
	local exit_code: number? = nil
	if not earlier and lines[first] then
		local code = string.match(lines[first], "^Exit code (%-?%d+)%s*$")
		if code then
			exit_code = tonumber(code)
			first += 1
			while first <= #lines and blank(lines[first]) do
				first += 1
			end
		end
	end
	local out = table.move(lines, first, #lines, 1, {})
	if #out > M.KEEP_LINES then
		out = table.move(out, #out - M.KEEP_LINES + 1, #out, 1, {})
		earlier = true
	end
	return { lines = out, earlier = earlier, exit_code = exit_code }
end

type Source = { text: string, more: number, earlier: boolean? }

local function whole_key(t: Tool): string?
	if t.output_truncated and type(t.chat) == "string" and t.chat ~= "" and type(t.id) == "string" and t.id ~= "" then
		return whole_key_parts(t.chat, t.id, t.execution_key)
	end
	return nil
end

local function open_key_of(t: Tool): string
	local list_key = (t :: any)._list_key
	local base = if type(list_key) == "string" and list_key ~= ""
		then list_key
		elseif type(t.id) == "string" and t.id ~= "" then t.id
		else nil
	local chat = if type(t.chat) == "string" and t.chat ~= "" then t.chat else nil
	local exec_key = if type(t.execution_key) == "string" and t.execution_key ~= "" then t.execution_key else nil
	return `{tuple_part(chat)}|{tuple_part(base)}|{tuple_part(exec_key)}`
end

local WHY = {
	offline = "ds.tool_detail.whole_offline",
	update = "ds.tool_detail.whole_update",
	unavailable = "ds.tool_detail.whole_unavailable",
	running = "ds.tool_detail.whole_running",
}

local function mono_note(text: () -> string, color: string): Node
	return ui.text {
		text,
		literal = true,
		px = "$space.3",
		font = "$font.mono",
		text_size = "$font.size.xs",
		line_height = "$font.line.xs",
		color = color,
	}
end

local function output_view(source: () -> Source, tool: () -> Tool): Node
	local cleaned = ui.computed(function(): Clean
		return M.clean(source().text or "")
	end)
	local line = (ui.theme.get("font.line.xs") :: number?) or 14
	local function whole(): string?
		return whole_key(tool())
	end
	local function blob(): Blob?
		local k = whole()
		return if k then WHOLE_OUTPUTS:get()[k] else nil
	end
	local function open_key(): string
		return open_key_of(tool())
	end
	local function is_open(): boolean
		if OUTPUT_OPEN:get()[open_key()] ~= true then
			return false
		end
		local b = blob()
		return whole() == nil or (b ~= nil and b.state == "ready")
	end
	local function long(): boolean
		return #cleaned:get().lines > M.FOLD_LINES or whole() ~= nil
	end
	local function folded(): boolean
		return long() and not is_open()
	end
	local function all_lines(): number
		local t = tool()
		if whole() and t.output_lines and not is_open() then
			return t.output_lines
		end
		return #cleaned:get().lines
	end
	local function loading(): boolean
		local b = blob()
		return OUTPUT_OPEN:get()[open_key()] == true and b ~= nil and b.state == "loading"
	end
	local function trouble(): string?
		local b = blob()
		if not b or b.state ~= "failed" then
			return nil
		end
		return locale.s(WHY[b.error or ""] or "ds.tool_detail.whole_failed")
	end
	local function text(): string
		local c = cleaned:get()
		if folded() then
			return join_lines(c.lines, M.FOLD_LINES)
		end
		return join_lines(c.lines, nil)
	end
	local function code(): number?
		local c = tool().exit_code or cleaned:get().exit_code
		return if c and c ~= 0 then c else nil
	end
	local function failed(): boolean
		return tool().failed == true or code() ~= nil
	end
	local function more(): number
		return if folded() then 0 else source().more
	end
	local function label(): string
		if loading() then
			return locale.s("ds.tool_detail.loading_all_lines", { n = tostring(all_lines()) })
		end
		return if is_open()
			then locale.s("ds.activity.show_fewer_lines")
			else locale.s("ds.activity.show_all_lines", { n = tostring(all_lines()) })
	end
	return ui.column {
		w_full = true,
		gap = "$space.1",
		class = "tool-output",
		ui.column {
			w_full = true,
			py = "$space.2",
			gap = "$space.1",
			rounded = "$radius.md",
			bg = "$zeron.code.wash",
			border = 1,
			border_color = function(): string
				return if failed() then "$zeron.tone.danger.edge" else "#00000000"
			end,
			overflow = "hidden",
			ui.show(function(): boolean
				return cleaned:get().earlier or source().earlier == true
			end, mono_note(function(): string
				return locale.s("ds.tool_detail.earlier_trimmed")
			end, "$text.tertiary")),
			ui.show(
				function(): boolean
					return #cleaned:get().lines > 0
				end,
				ui.column {
					w_full = true,
					min_w = 0,
					fade = function(): { number }
						return if folded() and #cleaned:get().lines > M.FOLD_LINES then { 0, line * FADE_LINES } else { 0, 0 }
					end,
					ui.scroll_x {
						w_full = true,
						fade_x = { 16, 32 },
						fade_overflow = true,
						ui.text {
							text,
							literal = true,
							class = "tool-output-text",
							px = "$space.3",
							font = "$font.mono",
							text_size = "$font.size.xs",
							line_height = "$font.line.xs",
							color = "$text.secondary",
						},
					},
				}
			),
			ui.show(function(): boolean
				return more() > 0
			end, mono_note(function(): string
				return locale.s("ds.tool_detail.more_lines", { n = more() })
			end, "$text.tertiary")),
			ui.show(
				function(): boolean
					return code() ~= nil
				end,
				ui.text {
					function(): string
						return locale.s("ds.tool_detail.exit_code", { code = tostring(code() or 0) })
					end,
					class = "tool-exit-code",
					px = "$space.3",
					text_size = "$font.size.xs",
					line_height = "$font.line.xs",
					color = "$zeron.tone.danger.ink",
				}
			),
		},
		ui.show(
			function(): boolean
				return trouble() ~= nil
			end,
			ui.text {
				function(): string
					return trouble() or ""
				end,
				class = "tool-output-trouble",
				px = "$space.1",
				text_size = "$font.size.xs",
				line_height = "$font.line.xs",
				color = "$text.tertiary",
			}
		),
		ui.show(
			long,
			FoldButton.FoldButton {
				label = label,
				open = is_open,
				class = "tool-output-fold",
				on_click = function()
					if loading() then
						return
					end
					local opening = not is_open()
					local all = table.clone(OUTPUT_OPEN:peek())
					all[open_key()] = if opening then true else nil
					OUTPUT_OPEN:set(all)
					local t = tool()
					if opening and whole_key(t) and type(t.chat) == "string" and t.chat ~= "" and type(t.id) == "string" and t.id ~= "" then
						request_whole(t.chat, t.id, t.execution_key)
					end
				end,
				place = { self = "start" },
			}
		),
	}
end

local function more_line(n: number?): Node?
	if not n or n <= 0 then
		return nil
	end
	return ui.text {
		function(): string
			return locale.s("ds.tool_detail.more_lines", { n = n })
		end,
		literal = true,
		px = "$space.3",
		pb = "$space.2",
		font = "$font.mono",
		text_size = "$font.size.xs",
		color = "$text.tertiary",
	}
end

local function diff_line(l: Line): Node
	local body = if type(l.text) == "string" then l.text else ""
	if l.kind == "hunk" then
		return ui.text {
			body,
			literal = true,
			h = LINE,
			px = "$space.3",
			font = "$font.mono",
			text_size = "$font.size.xs",
			color = "$text.tertiary",
		}
	end
	local wash = if l.kind == "+" then "$zeron.tone.success.wash" elseif l.kind == "-" then "$zeron.tone.danger.wash" else nil
	local ink = if l.kind == "+" then "$zeron.diff.added" elseif l.kind == "-" then "$zeron.diff.removed" else "$text.tertiary"
	local function num(n: number?): Node
		return ui.text {
			if n then tostring(n) else "",
			w = NUM,
			shrink = 0,
			align = "right",
			font = "$font.mono",
			text_size = "$font.size.xs",
			color = "$text.tertiary",
			tabular = true,
		}
	end
	return ui.row {
		w_full = true,
		h = LINE,
		items = "center",
		bg = wash,
		num(l.old),
		num(l.new),
		ui.text { l.kind or " ", w = SIGN, shrink = 0, align = "center", font = "$font.mono", text_size = "$font.size.sm", color = ink },
		ui.text {
			(string.gsub(body, "\t", "    ")),
			literal = true,
			shrink = 0,
			pr = "$space.3",
			font = "$font.mono",
			text_size = "$font.size.xs",
			color = "$text.primary",
		},
	}
end

local function diff_view(d: Diff): Node
	local rows: { Node } = {}
	if type(d.lines) == "table" then
		for _, l in d.lines do
			if type(l) == "table" then
				table.insert(rows, diff_line(l))
			end
		end
	end
	return ui.column {
		w_full = true,
		rounded = "$radius.md",
		bg = "$zeron.code.wash",
		overflow = "hidden",
		py = "$space.1",
		class = "tool-diff",
		label = if type(d.path) == "string" and d.path ~= "" then locale.t("ds.tool_detail.diff_of", { path = d.path }) else locale.t("ds.tool_detail.diff_of_file"),
		ui.column { w_full = true, table.unpack(rows) },
		more_line(d.more),
	}
end

local function stats_view(stats: { Stat }): Node
	local rows: { Node } = {}
	if type(stats) == "table" then
		for _, s in stats do
			if type(s) == "table" then
				table.insert(rows, ui.row {
					gap = "$space.2",
					items = "center",
					h = 24,
					ui.text { if type(s.path) == "string" then s.path else "", literal = true, truncate = true, font = "$font.mono", text_size = "$font.size.xs", color = "$text.primary", min_w = 0 },
					ui.text { `+{s.added or 0}`, shrink = 0, tabular = true, font = "$font.mono", text_size = "$font.size.xs", color = "$success" },
					ui.text { `−{s.removed or 0}`, shrink = 0, tabular = true, font = "$font.mono", text_size = "$font.size.xs", color = "$danger" },
				})
			end
		end
	end
	return ui.column {
		w_full = true,
		px = "$space.3",
		py = "$space.1",
		rounded = "$radius.md",
		bg = "$zeron.code.wash",
		class = "tool-stats",
		table.unpack(rows),
	}
end

local function has_output(t: Tool): boolean
	return (type(t.output) == "string" and not blank(t.output)) or (t.exit_code ~= nil and t.exit_code ~= 0)
end

M.ToolDetail = ui.component(function(props: { tool: () -> Tool }): Node
	local function now(): Tool
		return props.tool()
	end
	local shown = ui.computed(function(): any
		local t = now()
		local blobs = BLOBS:get()
		local r = shown_ref(t, blobs)
		if r then
			return { key = `blob:{r}`, value = blobs[r].value }
		end
		if type(t.diff) == "table" then
			return { key = "diff", value = t.diff }
		end
		if type(t.stats) == "table" and #t.stats > 0 then
			return { key = "stats", value = t.stats }
		end
		if has_output(t) then
			return { key = "output" }
		end
		return { key = "none" }
	end)
	ui.effect(function()
		local t = now()
		local r = t.output_ref
		if r and fetches_output(t) and BLOBS:peek()[r] == nil then
			request_blob(r)
		end
	end)
	local function affordance(): (string?, string?)
		local t = now()
		local blobs = BLOBS:get()
		local showing = shown_ref(t, blobs)
		for _, c in { { r = t.diff_ref, what = "diff", bytes = nil }, { r = t.output_ref, what = "output", bytes = t.output_bytes } } do
			local r = c.r
			if not r then
				continue
			end
			local b = blobs[r]
			if not b and c.what == "output" and fetches_output(t) then
				continue
			end
			if b and b.state == "ready" then
				if showing == r then
					continue
				end
				return r, locale.s("ds.tool_detail.show_full", { what = c.what })
			elseif b and b.state == "loading" then
				return r, locale.s("ds.tool_detail.loading_full", { what = c.what })
			elseif b and b.state == "failed" then
				return r, locale.s("ds.tool_detail.failed_full", { what = c.what })
			end
			return r,
				if c.bytes
					then locale.s("ds.tool_detail.show_full_size", { what = c.what, size = kb(c.bytes) })
					else locale.s("ds.tool_detail.show_full", { what = c.what })
		end
		return nil, nil
	end
	return ui.column {
		w_full = true,
		gap = "$space.1",
		class = "tool-detail",
		ui.presence(function(): string
			return shown:get().key
		end, function(key: string): Node
			local s = shown:peek()
			if key == "none" then
				return ui.div {}
			elseif key == "stats" then
				return stats_view(s.value)
			elseif key == "output" then
				return output_view(function(): Source
					local t = now()
					local k = whole_key(t)
					local b = if k and OUTPUT_OPEN:get()[open_key_of(t)] then WHOLE_OUTPUTS:get()[k] else nil
					if b and b.state == "ready" and type(b.value) == "table" and type(b.value.text) == "string" then
						return { text = b.value.text, more = 0, earlier = b.value.trimmed == true }
					end
					return { text = if type(t.output) == "string" then t.output else "", more = 0 }
				end, now)
			end
			local v = s.value
			if type(v) ~= "table" then
				return ui.div {}
			end
			if v.kind == "diff" then
				return diff_view(v)
			end
			local fetched: Source = {
				text = if is_dense_strings(v.lines) then table.concat(v.lines, "\n") else table.concat(normalize_lines(v.lines), "\n"),
				more = if type(v.more) == "number" then v.more else 0,
			}
			return output_view(function(): Source
				return fetched
			end, now)
		end),
		ui.show(
			function(): boolean
				local r = affordance()
				return r ~= nil
			end,
			ui.button {
				label = function(): string
					local _, label = affordance()
					return label or ""
				end,
				self = "start",
				h = 24,
				px = "$space.1",
				rounded = "$radius.md",
				bg = "#00000000",
				color = "$text.tertiary",
				hover = { bg = "$hover", color = "$text.primary" },
				active = { bg = "$pressed", color = "$text.primary" },
				cursor = "pointer",
				on_click = function()
					local r = affordance()
					if r then
						request_blob(r)
					end
				end,
				ui.text {
					function(): string
						local _, label = affordance()
						return label or ""
					end,
					text_size = "$font.size.xs",
				},
			}
		),
	}
end)

function M.has(t: Tool): boolean
	return has_output(t) or type(t.diff) == "table" or t.output_ref ~= nil or t.diff_ref ~= nil or (type(t.stats) == "table" and #t.stats > 0)
end

function M.forget()
	BLOBS:set({})
	WHOLE_OUTPUTS:set({})
	OUTPUT_OPEN:set({})
end

return M
