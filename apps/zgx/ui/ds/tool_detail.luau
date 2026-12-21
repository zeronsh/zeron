local locale = require("@self/locale")
local Badge = require("@self/badge")
local Icon = require("@self/icon")
local Syntax = require("@self/syntax")
local control = require("@self/control")

local M = {}

export type Line = { kind: string, old: number?, new: number?, text: string }
export type Diff = { kind: "diff", path: string?, lines: { Line }, added: number?, removed: number?, more: number? }
export type Output = { kind: "output", lines: { string }, more: number? }
export type Stat = { path: string, added: number, removed: number }
export type Tool = {
	id: string,
	kind: string?,
	target: string?,
	call: string?,
	call_raw: string?,
	prose: boolean?,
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
local OUT_LINE = 19
local MAX_VISIBLE_LINES = 14
local MAX_OUTPUT_HEIGHT = MAX_VISIBLE_LINES * OUT_LINE + 20
local MAX_DIFF_HEIGHT = 340
local FOOTER_HEIGHT = 26
local HIGHLIGHT_MAX_BYTES = 16384
local HIGHLIGHT_MAX_LINES = 200
local LINE = 21
local NUM, SIGN = 34, 16

local BLOBS = ui.state("tool_blobs", {} :: { [string]: Blob })
local WHOLE_OUTPUTS = ui.state("tool_whole_outputs", {} :: { [string]: Blob })
local MAX_CACHED_BLOBS = 128
local asked = 0

M.fetch = function(blob_ref: string): any
	return ui.call("chat.tool_blob", { ref = blob_ref })
end

M.fetch_output = function(chat: string, id: string, execution_key: string?): any
	return ui.call("chat.tool_output", { chat = chat, id = id, execution_key = execution_key })
end

local function put(store: State<{ [string]: Blob }>, key: string, blob: Blob)
	local current = store:peek()
	if current[key] == nil then
		local count = 0
		local oldest_key: string? = nil
		local oldest_order = math.huge
		for k, v in current do
			count += 1
			local ord = if type(v) == "table" and type(v.order) == "number" then v.order else 0
			if ord < oldest_order then
				oldest_order = ord
				oldest_key = k
			end
		end
		if count >= MAX_CACHED_BLOBS and oldest_key ~= nil then
			store:set_key(oldest_key, nil :: any)
		end
	end
	store:set_key(key, blob)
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

local function whole_key(t: Tool): string?
	if t.output_truncated and type(t.chat) == "string" and t.chat ~= "" and type(t.id) == "string" and t.id ~= "" then
		return whole_key_parts(t.chat, t.id, t.execution_key)
	end
	return nil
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
	return t.output_ref ~= nil and whole_key(t) == nil and t.diff_ref == nil and t.diff == nil and not (t.stats and #t.stats > 0)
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

local function detect_output_lang(t: Tool, lines: { string }): string?
	local n = #lines
	if n == 0 or n > HIGHLIGHT_MAX_LINES then
		return nil
	end
	if t.kind == "read" and type(t.target) == "string" and t.target ~= "" then
		local lang = Syntax.language(t.target)
		if lang ~= "" and Syntax.highlighter(lang) ~= nil then
			return lang
		end
	end
	local first = (string.gsub(lines[1], "^%s+", ""))
	local last = (string.gsub(lines[n], "%s+$", ""))
	local first_ch = string.sub(first, 1, 1)
	local last_ch = string.sub(last, -1)
	if first_ch == "{" then
		local looks_json = first == "{}"
			or string.find(first, '"', 1, true) ~= nil
			or (n >= 2 and string.match(lines[2], '^%s*"[^"]+"%s*:') ~= nil)
		if looks_json and (last_ch == "}" or (n >= 2 and string.match(lines[2], '^%s*"[^"]+"%s*:') ~= nil)) then
			return "json"
		end
	elseif first_ch == "[" then
		local looks_json = first == "[]"
			or string.find(first, '"', 1, true) ~= nil
			or string.find(first, "{", 1, true) ~= nil
			or (n >= 2 and (string.find(lines[2], '"', 1, true) ~= nil or string.find(lines[2], "{", 1, true) ~= nil))
		if looks_json and (last_ch == "]" or (n >= 2 and string.match(lines[2], '^%s*[%{"%[]') ~= nil)) then
			return "json"
		end
	end
	if string.sub(first, 1, 11) == "diff --git " or (string.sub(first, 1, 4) == "--- " and n >= 2 and string.sub(lines[2], 1, 4) == "+++ ") then
		return "diff"
	end
	if (string.sub(first, 1, 2) == "#!" and string.find(first, "sh", 3, true) ~= nil)
		or string.match(first, "^export%s+[%a_][%w_]*=") ~= nil
	then
		return "shell"
	end
	return nil
end

local function highlighted_node(
	text: string,
	lang: string?,
	opts: {
		class: string?,
		px: string?,
		pr: string?,
		color: string?,
		line_height: any?,
		shrink: number?,
	}
): Node
	local base_color = opts.color or "$zeron.title"
	if lang ~= nil and Syntax.highlighter(lang) ~= nil and #text > 0 and #text <= HIGHLIGHT_MAX_BYTES then
		local props: { [any]: any } = {
			class = opts.class,
			px = opts.px,
			pr = opts.pr,
			shrink = opts.shrink,
			font = "$font.mono",
			text_size = "$font.size.sm",
			line_height = opts.line_height,
			color = base_color,
			literal = true,
		}
		for i, line in Syntax.lines(text, lang) do
			if i > 1 then
				table.insert(props, ui.span { "\n", literal = true })
			end
			for _, run in line do
				table.insert(props, ui.span { run.text, color = run.color, literal = true })
			end
		end
		return ui.rich(props)
	end
	return ui.text {
		text,
		literal = true,
		class = opts.class,
		px = opts.px,
		pr = opts.pr,
		shrink = opts.shrink,
		font = "$font.mono",
		text_size = "$font.size.sm",
		line_height = opts.line_height,
		color = base_color,
	}
end

local WHY = {
	offline = "ds.tool_detail.whole_offline",
	update = "ds.tool_detail.whole_update",
	unavailable = "ds.tool_detail.whole_unavailable",
	running = "ds.tool_detail.whole_running",
}

local function divider(): Node
	return ui.div {
		w_full = true,
		h = 1,
		bg = "$border.subtle",
		shrink = 0,
	}
end

local function mono_note(text: () -> string, color: string): Node
	return ui.text {
		text,
		literal = true,
		px = "$space.3",
		font = "$font.mono",
		text_size = "$font.size.xs",
		line_height = ui.raw(OUT_LINE, "crisp mono leading inside tool cards"),
		color = color,
	}
end

local CopyButton = ui.component(function(props: { text: () -> string, compact: boolean? }): Node
	local copied = ui.use_state(false)
	local stop: (() -> ())? = nil
	local function copy()
		local body = props.text()
		if body == "" then
			return
		end
		ui.clipboard.write(body)
		copied:set(true)
		if stop then
			stop()
		end
		stop = ui.after(1400, function()
			copied:set(false)
		end)
	end
	if props.compact then
		return ui.button {
			label = function(): string
				return if copied:get() then locale.s("ds.markdown.copied") else locale.s("common.copy")
			end,
			w = 22,
			h = 22,
			p = 0,
			shrink = 0,
			items = "center",
			justify = "center",
			rounded = "$radius.sm",
			bg = "#00000000",
			color = function(): string
				return if copied:get() then "$success" else "$text.tertiary"
			end,
			hover = { bg = "$hover", color = "$text.primary" },
			active = { bg = "$pressed" },
			focus = control.ring,
			cursor = "pointer",
			selectable = false,
			on_click = copy,
			Icon {
				name = function()
					return if copied:get() then "check" else "copy"
				end,
				size = 12,
			},
		}
	end
	return ui.button {
		label = function(): string
			return if copied:get() then locale.s("ds.markdown.copied") else locale.s("common.copy")
		end,
		h = 20,
		px = "$zeron.space.tight",
		gap = "$space.1",
		shrink = 0,
		items = "center",
		rounded = "$radius.sm",
		bg = "#00000000",
		color = function(): string
			return if copied:get() then "$success" else "$text.tertiary"
		end,
		hover = { bg = "$hover", color = "$text.primary" },
		active = { bg = "$pressed" },
		focus = control.ring,
		cursor = "pointer",
		selectable = false,
		on_click = copy,
		Icon {
			name = function()
				return if copied:get() then "check" else "copy"
			end,
			size = 12,
		},
		ui.text {
			function(): string
				return if copied:get() then locale.s("ds.markdown.copied") else locale.s("common.copy")
			end,
			text_size = "$font.size.xs",
		},
	}
end)

local function same_path(diff_path: string?, target: string?): boolean
	if type(diff_path) ~= "string" or diff_path == "" or type(target) ~= "string" or target == "" then
		return false
	end
	if diff_path == target then
		return true
	end
	return #diff_path > #target and string.sub(diff_path, -(#target + 1)) == "/" .. target
end

local function exec_call_text(t: Tool): string?
	if t.kind == "exec" and not t.prose and type(t.call_raw) == "string" and t.call_raw ~= "" then
		return t.call_raw
	end
	return t.call
end

local function call_needs_block(t: Tool, embedded: boolean): boolean
	local call = exec_call_text(t)
	if type(call) ~= "string" or call == "" then
		return false
	end
	if not embedded then
		return true
	end
	if t.kind == "exec" then
		if t.prose then
			return call ~= t.target or #call > 56
		end
		return string.find(call, "\n", 1, true) ~= nil
	end
	return call ~= t.target or #call > 56
end

local function call_header(now: () -> Tool, embedded: boolean): Node
	return ui.row {
		w_full = true,
		px = "$space.3",
		py = "$zeron.space.snug",
		gap = "$space.2",
		items = "start",
		class = "tool-call-header",
		ui.show(
			function(): boolean
				local t = now()
				return not embedded and t.kind == "exec" and not t.prose
			end,
			function(): Node
				return ui.text {
					"$",
					literal = true,
					shrink = 0,
					selectable = false,
					font = "$font.mono",
					text_size = "$font.size.sm",
					line_height = ui.raw(OUT_LINE, "aligned with the command text"),
					color = "$text.tertiary",
				}
			end
		),
		ui.show(
			function(): boolean
				return now().prose == true
			end,
			function(): Node
				return ui.text {
					function(): string
						local c = now().call
						return if type(c) == "string" then c else ""
					end,
					literal = true,
					wrap = true,
					grow = 1,
					min_w = 0,
					text_size = "$font.size.sm",
					line_height = "$font.line.sm",
					color = "$text.primary",
				}
			end,
			function(): Node
				return ui.scroll_x {
					grow = 1,
					min_w = 0,
					fade_x = { 12, 24 },
					fade_overflow = true,
					ui.presence(function(): string
						local c = exec_call_text(now())
						return if type(c) == "string" then c else ""
					end, function(cmd: string): Node
						return highlighted_node(cmd, if now().kind == "exec" then "shell" else nil, {
							shrink = 0,
							pr = "$space.2",
							line_height = ui.raw(OUT_LINE, "comfortable mono leading"),
							color = "$text.primary",
						})
					end),
				}
			end
		),
		ui.show(
			function(): boolean
				return not embedded
			end,
			function(): Node
				return CopyButton {
					text = function(): string
						local c = exec_call_text(now())
						return if type(c) == "string" then c else ""
					end,
					compact = true,
				}
			end
		),
	}
end

local function affordance_button(affordance: () -> (string?, string?)): Node
	return ui.button {
		label = function(): string
			local _, label = affordance()
			return label or ""
		end,
		h = 20,
		px = "$zeron.space.tight",
		shrink = 0,
		items = "center",
		rounded = "$radius.sm",
		bg = "#00000000",
		color = "$text.secondary",
		hover = { bg = "$hover", color = "$text.primary" },
		active = { bg = "$pressed", color = "$text.primary" },
		focus = control.ring,
		cursor = "pointer",
		selectable = false,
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
			weight = "$font.weight.medium",
		},
	}
end

local function output_view(source: () -> Source, tool: () -> Tool, affordance: () -> (string?, string?)): Node
	local cleaned = ui.computed(function(): Clean
		return M.clean(source().text or "")
	end)
	local function whole(): string?
		return whole_key(tool())
	end
	local function blob(): Blob?
		local k = whole()
		return if k then WHOLE_OUTPUTS:get()[k] else nil
	end
	local function loading(): boolean
		local b = blob()
		return b ~= nil and b.state == "loading"
	end
	local function trouble(): string?
		local b = blob()
		if not b or b.state ~= "failed" then
			return nil
		end
		local t = tool()
		if t.output_ref then
			local fb = BLOBS:get()[t.output_ref]
			if fb and (fb.state == "ready" or fb.state == "loading") then
				return nil
			end
		end
		return locale.s(WHY[b.error or ""] or "ds.tool_detail.whole_failed")
	end
	local function retry_whole()
		local t = tool()
		if whole_key(t) and type(t.chat) == "string" and t.chat ~= "" and type(t.id) == "string" and t.id ~= "" then
			request_whole(t.chat, t.id, t.execution_key)
		end
	end
	local function full_text(): string
		return join_lines(cleaned:get().lines, nil)
	end
	local function code(): number?
		local t = tool()
		local b = blob()
		local c = t.exit_code
			or (if b and b.state == "ready" and type(b.value) == "table" and type(b.value.exit_code) == "number" and b.value.exit_code ~= 0 then b.value.exit_code else nil)
			or cleaned:get().exit_code
			or (if type(t.output) == "string" then M.clean(t.output).exit_code else nil)
		return if c and c ~= 0 then c else nil
	end
	local function more(): number
		return source().more
	end
	local function has_affordance(): boolean
		local r = affordance()
		return r ~= nil
	end
	local function total_lines(): number
		local t = tool()
		local b = blob()
		if whole() and t.output_lines and (not b or b.state ~= "ready") then
			return t.output_lines
		end
		return #cleaned:get().lines
	end
	local function has_footer(): boolean
		return code() ~= nil or loading() or trouble() ~= nil or has_affordance() or #cleaned:get().lines >= 2
	end
	local function show_line_count(): boolean
		return code() == nil and not loading() and trouble() == nil and not has_affordance() and #cleaned:get().lines >= 2
	end
	local lang = ui.computed(function(): string?
		return detect_output_lang(tool(), cleaned:get().lines)
	end)
	local function body_column(): Node
		return ui.column {
			w_full = true,
			py = "$zeron.space.snug",
			gap = "$space.1",
			ui.show(function(): boolean
				return cleaned:get().earlier or source().earlier == true
			end, function(): Node
				return mono_note(function(): string
					return locale.s("ds.tool_detail.earlier_trimmed")
				end, "$text.tertiary")
			end),
			ui.show(
				function(): boolean
					return #cleaned:get().lines > 0
				end,
				function(): Node
					return ui.scroll_x {
						w_full = true,
						fade_x = { 16, 32 },
						fade_overflow = true,
						ui.presence(function(): string
							local l = lang:get()
							if l == nil then
								return "plain"
							end
							return `hl:{l}:{full_text()}`
						end, function(mode: string): Node
							if mode == "plain" then
								return ui.text {
									full_text,
									literal = true,
									class = "tool-output-text",
									px = "$space.3",
									font = "$font.mono",
									text_size = "$font.size.sm",
									line_height = ui.raw(OUT_LINE, "comfortable mono leading"),
									color = "$zeron.title",
								}
							end
							return highlighted_node(full_text(), lang:peek(), {
								class = "tool-output-text",
								px = "$space.3",
								line_height = ui.raw(OUT_LINE, "comfortable mono leading"),
								color = "$zeron.title",
							})
						end),
					}
				end
			),
			ui.show(function(): boolean
				return more() > 0
			end, function(): Node
				return mono_note(function(): string
					return locale.s("ds.tool_detail.more_lines", { n = more() })
				end, "$text.tertiary")
			end),
		}
	end
	return ui.column {
		w_full = true,
		class = "tool-output",
		ui.show(
			function(): boolean
				return #cleaned:get().lines > MAX_VISIBLE_LINES
			end,
			function(): Node
				return ui.scroll {
					w_full = true,
					h = ui.raw(MAX_OUTPUT_HEIGHT, "bounded scrollable terminal output well"),
					fade = { 14, 14 },
					fade_overflow = true,
					body_column(),
				}
			end,
			body_column
		),
		ui.show(
			has_footer,
			function(): Node
				return ui.column {
					w_full = true,
					divider(),
					ui.row {
						w_full = true,
						h = FOOTER_HEIGHT,
						px = "$zeron.space.tight",
						gap = "$space.1",
						items = "center",
						selectable = false,
						ui.show(
							function(): boolean
								return code() ~= nil
							end,
							function(): Node
								return Badge.Badge {
									function(): string
										return locale.s("ds.tool_detail.exit_code", { code = tostring(code() or 0) })
									end,
									class = "tool-exit-code",
									tone = "danger",
									size = "sm",
									tabular = true,
								}
							end
						),
						ui.show(
							loading,
							function(): Node
								return ui.text {
									function(): string
										return locale.s("ds.tool_detail.loading_all_lines", { n = tostring(total_lines()) })
									end,
									class = "tool-output-loading",
									ml = "$zeron.space.tight",
									text_size = "$font.size.xs",
									tabular = true,
									color = "$text.tertiary",
								}
							end
						),
						ui.show(
							function(): boolean
								return trouble() ~= nil
							end,
							function(): Node
								return ui.button {
									label = locale.t("common.retry"),
									class = "tool-output-retry",
									h = 20,
									px = "$zeron.space.tight",
									shrink = 0,
									items = "center",
									rounded = "$radius.sm",
									bg = "#00000000",
									color = "$text.secondary",
									hover = { bg = "$hover", color = "$text.primary" },
									active = { bg = "$pressed", color = "$text.primary" },
									focus = control.ring,
									cursor = "pointer",
									selectable = false,
									on_click = retry_whole,
									ui.text {
										locale.t("common.retry"),
										text_size = "$font.size.xs",
										weight = "$font.weight.medium",
									},
								}
							end
						),
						ui.show(has_affordance, function(): Node
							return affordance_button(affordance)
						end),
						ui.show(
							show_line_count,
							function(): Node
								return ui.text {
									function(): string
										return locale.s("ds.file_viewer.lines", { n = #cleaned:get().lines })
									end,
									ml = "$zeron.space.tight",
									text_size = "$font.size.xs",
									tabular = true,
									color = "$text.tertiary",
								}
							end
						),
						ui.div { grow = 1 },
						ui.show(
							function(): boolean
								return #cleaned:get().lines > 0
							end,
							function(): Node
								return CopyButton { text = full_text }
							end
						),
					},
					ui.show(
						function(): boolean
							return trouble() ~= nil
						end,
						function(): Node
							return ui.text {
								function(): string
									return trouble() or ""
								end,
								class = "tool-output-trouble",
								px = "$space.3",
								pb = "$space.2",
								text_size = "$font.size.xs",
								line_height = "$font.line.xs",
								color = "$text.tertiary",
							}
						end
					),
				}
			end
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
			text_size = "$font.size.sm",
			color = "$text.primary",
		},
	}
end

local function diff_view(d: Diff, hide_header: boolean): Node
	local rows: { Node } = {}
	if type(d.lines) == "table" then
		for _, l in d.lines do
			if type(l) == "table" then
				table.insert(rows, diff_line(l))
			end
		end
	end
	local has_head = not hide_header and type(d.path) == "string" and d.path ~= ""
	return ui.column {
		w_full = true,
		class = "tool-diff",
		label = if type(d.path) == "string" and d.path ~= ""
			then locale.t("ds.tool_detail.diff_of", { path = d.path })
			else locale.t("ds.tool_detail.diff_of_file"),
		if has_head
			then ui.column {
				w_full = true,
				ui.row {
					w_full = true,
					h = 30,
					px = "$space.3",
					gap = "$space.2",
					items = "center",
					selectable = false,
					ui.text {
						d.path :: string,
						literal = true,
						truncate = true,
						grow = 1,
						min_w = 0,
						font = "$font.mono",
						text_size = "$font.size.xs",
						color = "$text.secondary",
					},
					if type(d.added) == "number" and d.added > 0
						then ui.text { `+{d.added}`, shrink = 0, tabular = true, font = "$font.mono", text_size = "$font.size.xs", color = "$zeron.diff.added" }
						else nil,
					if type(d.removed) == "number" and d.removed > 0
						then ui.text { `−{d.removed}`, shrink = 0, tabular = true, font = "$font.mono", text_size = "$font.size.xs", color = "$zeron.diff.removed" }
						else nil,
				},
				divider(),
			}
			else nil,
		if #rows > 16
			then ui.scroll {
				w_full = true,
				h = ui.raw(MAX_DIFF_HEIGHT, "bounded scrollable diff well"),
				fade = { 14, 14 },
				fade_overflow = true,
				ui.scroll_x {
					w_full = true,
					fade_x = { 16, 32 },
					fade_overflow = true,
					ui.column { w_full = true, py = "$space.2", table.unpack(rows) },
				},
			}
			else ui.scroll_x {
				w_full = true,
				fade_x = { 16, 32 },
				fade_overflow = true,
				ui.column { w_full = true, py = "$space.2", table.unpack(rows) },
			},
		more_line(d.more),
	}
end

local function stats_view(stats: { Stat }, affordance: () -> (string?, string?)): Node
	local rows: { Node } = {}
	if type(stats) == "table" then
		for _, s in stats do
			if type(s) == "table" then
				table.insert(rows, ui.row {
					w_full = true,
					gap = "$space.2",
					items = "center",
					h = 24,
					ui.text { if type(s.path) == "string" then s.path else "", literal = true, truncate = true, grow = 1, font = "$font.mono", text_size = "$font.size.sm", color = "$zeron.title", min_w = 0 },
					ui.text { `+{s.added or 0}`, shrink = 0, tabular = true, font = "$font.mono", text_size = "$font.size.xs", color = "$zeron.diff.added" },
					ui.text { `−{s.removed or 0}`, shrink = 0, tabular = true, font = "$font.mono", text_size = "$font.size.xs", color = "$zeron.diff.removed" },
				})
			end
		end
	end
	return ui.column {
		w_full = true,
		class = "tool-stats",
		ui.column {
			w_full = true,
			px = "$space.3",
			py = "$space.2",
			table.unpack(rows),
		},
		ui.show(
			function(): boolean
				local r = affordance()
				return r ~= nil
			end,
			function(): Node
				return ui.column {
					w_full = true,
					divider(),
					ui.row {
						w_full = true,
						h = FOOTER_HEIGHT,
						px = "$zeron.space.tight",
						items = "center",
						selectable = false,
						affordance_button(affordance),
					},
				}
			end
		),
	}
end

local function has_output(t: Tool): boolean
	return (type(t.output) == "string" and not blank(t.output)) or (t.exit_code ~= nil and t.exit_code ~= 0)
end

M.CopyButton = CopyButton
M.highlighted_node = highlighted_node

M.ToolDetail = ui.component(function(props: { tool: () -> Tool, embedded: boolean? }): Node
	local embedded = props.embedded == true
	local function now(): Tool
		return props.tool()
	end
	local diff_shown = ui.computed(function(): any
		local t = now()
		local blobs = BLOBS:get()
		local dr = t.diff_ref
		if dr then
			local db = blobs[dr]
			if db and db.state == "ready" then
				return { key = `blob:{dr}`, value = db.value }
			end
		end
		if type(t.diff) == "table" then
			return { key = "diff", value = t.diff }
		end
		if type(t.stats) == "table" and #t.stats > 0 then
			return { key = "stats", value = t.stats }
		end
		return { key = "none" }
	end)
	local output_shown = ui.computed(function(): any
		local t = now()
		local wk = whole_key(t)
		local whole_blob = if wk then WHOLE_OUTPUTS:get()[wk] else nil
		if whole_blob and whole_blob.state == "ready" then
			return { key = "output" }
		end
		local blobs = BLOBS:get()
		local or_ref = t.output_ref
		if or_ref then
			local ob = blobs[or_ref]
			if ob and ob.state == "ready" then
				return { key = `blob:{or_ref}`, value = ob.value }
			end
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
		local wk = whole_key(t)
		if wk then
			local wb = WHOLE_OUTPUTS:get()[wk]
			if wb == nil and type(t.chat) == "string" and t.chat ~= "" and type(t.id) == "string" and t.id ~= "" then
				request_whole(t.chat, t.id, t.execution_key)
			elseif r and wb and wb.state == "failed" and (wb.error == "unavailable" or wb.error == "update") and BLOBS:peek()[r] == nil then
				request_blob(r)
			end
		end
	end)
	local function ref_affordance(r: string?, what: string, bytes: number?): (string?, string?)
		if not r then
			return nil, nil
		end
		local t = now()
		if what == "output" then
			local wk = whole_key(t)
			if wk then
				local wb = WHOLE_OUTPUTS:get()[wk]
				if wb and wb.state == "ready" then
					return nil, nil
				end
			end
		end
		local blobs = BLOBS:get()
		local b = blobs[r]
		if not b and what == "output" and fetches_output(t) then
			return nil, nil
		end
		if b and b.state == "ready" then
			return nil, nil
		elseif b and b.state == "loading" then
			return r, locale.s("ds.tool_detail.loading_full", { what = what })
		elseif b and b.state == "failed" then
			return r, locale.s("ds.tool_detail.failed_full", { what = what })
		end
		return r,
			if bytes
				then locale.s("ds.tool_detail.show_full_size", { what = what, size = kb(bytes) })
				else locale.s("ds.tool_detail.show_full", { what = what })
	end
	local function diff_affordance(): (string?, string?)
		return ref_affordance(now().diff_ref, "diff", nil)
	end
	local function output_affordance(): (string?, string?)
		local t = now()
		return ref_affordance(t.output_ref, "output", t.output_bytes)
	end
	local function combined_affordance(): (string?, string?)
		local dr, dl = diff_affordance()
		if dr then
			return dr, dl
		end
		return output_affordance()
	end
	local function has_call_block(): boolean
		return call_needs_block(now(), embedded)
	end
	local function has_diff_section(): boolean
		return diff_shown:get().key ~= "none"
	end
	local function has_output_section(): boolean
		return output_shown:get().key ~= "none"
	end
	local function has_body(): boolean
		if has_diff_section() or has_output_section() then
			return true
		end
		local r = combined_affordance()
		return r ~= nil
	end
	local container_props: { [any]: any } = {
		w_full = true,
		min_w = 0,
		class = "tool-detail",
		ui.show(function(): boolean
			return embedded and (has_call_block() or has_body())
		end, divider),
		ui.show(has_call_block, function(): Node
			return call_header(now, embedded)
		end),
		ui.show(function(): boolean
			return has_call_block() and has_body()
		end, divider),
		ui.presence(function(): string
			return diff_shown:get().key
		end, function(key: string): Node
			if key == "none" then
				return ui.show(
					function(): boolean
						local r = diff_affordance()
						return r ~= nil and not has_output_section()
					end,
					function(): Node
						return ui.row {
							w_full = true,
							h = FOOTER_HEIGHT,
							px = "$zeron.space.tight",
							items = "center",
							selectable = false,
							affordance_button(diff_affordance),
						}
					end
				)
			end
			local s = diff_shown:peek()
			if key == "stats" then
				return stats_view(s.value, diff_affordance)
			end
			local v = s.value
			if type(v) ~= "table" then
				return ui.div {}
			end
			local view = diff_view(v, embedded and same_path(v.path, now().target))
			if key == "diff" then
				return ui.column {
					w_full = true,
					view,
					ui.show(
						function(): boolean
							local r = diff_affordance()
							return r ~= nil
						end,
						function(): Node
							return ui.column {
								w_full = true,
								divider(),
								ui.row {
									w_full = true,
									h = FOOTER_HEIGHT,
									px = "$zeron.space.tight",
									items = "center",
									selectable = false,
									affordance_button(diff_affordance),
								},
							}
						end
					),
				}
			end
			return view
		end),
		ui.show(function(): boolean
			return has_diff_section() and has_output_section()
		end, divider),
		ui.presence(function(): string
			return output_shown:get().key
		end, function(key: string): Node
			if key == "none" then
				return ui.show(
					function(): boolean
						local r = output_affordance()
						return r ~= nil
					end,
					function(): Node
						return ui.row {
							w_full = true,
							h = FOOTER_HEIGHT,
							px = "$zeron.space.tight",
							items = "center",
							selectable = false,
							affordance_button(output_affordance),
						}
					end
				)
			elseif key == "output" then
				return output_view(function(): Source
					local t = now()
					local k = whole_key(t)
					local b = if k then WHOLE_OUTPUTS:get()[k] else nil
					if b and b.state == "ready" and type(b.value) == "table" and type(b.value.text) == "string" then
						return { text = b.value.text, more = 0, earlier = b.value.trimmed == true }
					end
					return { text = if type(t.output) == "string" then t.output else "", more = 0 }
				end, now, function(): (string?, string?)
					if not has_diff_section() then
						local dr, dl = diff_affordance()
						if dr then
							return dr, dl
						end
					end
					return output_affordance()
				end)
			end
			local s = output_shown:peek()
			local v = s.value
			if type(v) ~= "table" then
				return ui.div {}
			end
			local fetched: Source = {
				text = if is_dense_strings(v.lines) then table.concat(v.lines, "\n") else table.concat(normalize_lines(v.lines), "\n"),
				more = if type(v.more) == "number" then v.more else 0,
			}
			return output_view(function(): Source
				return fetched
			end, now, function(): (string?, string?)
				if not has_diff_section() then
					local dr, dl = diff_affordance()
					if dr then
						return dr, dl
					end
				end
				return output_affordance()
			end)
		end),
	}
	if not embedded then
		container_props.rounded = "$radius.lg"
		container_props.bg = "$zeron.prose.code.bg"
		container_props.border = 1
		container_props.border_color = "$zeron.prose.code.edge"
		container_props.overflow = "hidden"
	end
	return ui.column(container_props)
end)

function M.has(t: Tool): boolean
	return (type(t.call) == "string" and t.call ~= "")
		or has_output(t)
		or type(t.diff) == "table"
		or t.output_ref ~= nil
		or t.diff_ref ~= nil
		or (type(t.stats) == "table" and #t.stats > 0)
end

function M.forget()
	BLOBS:set({})
	WHOLE_OUTPUTS:set({})
end

return M
