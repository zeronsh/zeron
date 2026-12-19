local M = {}

export type FootnoteNote = {
	n: number,
	label: string,
	body: string,
	refs: number,
	tasks: { number }?,
}

export type Extracted = {
	body: string,
	notes: { FootnoteNote },
	sentinel: string,
	link_defs: string,
	body_tasks: { number }?,
}

local SUPERSCRIPT: { [string]: string } = {
	["0"] = "⁰",
	["1"] = "¹",
	["2"] = "²",
	["3"] = "³",
	["4"] = "⁴",
	["5"] = "⁵",
	["6"] = "⁶",
	["7"] = "⁷",
	["8"] = "⁸",
	["9"] = "⁹",
}

local function superscript(n: number): string
	local s = tostring(n)
	local out = table.create(#s)
	for i = 1, #s do
		local d = string.sub(s, i, i)
		out[i] = SUPERSCRIPT[d] or d
	end
	return table.concat(out)
end

local function normalize_label(label: string): string?
	if label == "" or string.find(label, "[\r\n%[%]]") then
		return nil
	end
	local trimmed = string.match(label, "^%s*(.-)%s*$") or ""
	if trimmed == "" then
		return nil
	end
	local collapsed = string.gsub(trimmed, "[ \t]+", " ")
	return string.lower(collapsed)
end

local function unique_sentinel(src: string): string
	local s = "zeron-fn-ref:"
	while string.find(src, s, 1, true) do
		s = s .. "x"
	end
	return s
end

local function split_lines(src: string): { string }
	local lines: { string } = {}
	local pos = 1
	local len = #src
	while pos <= len do
		local nl = string.find(src, "\n", pos, true)
		local line: string
		if nl then
			line = string.sub(src, pos, nl - 1)
			pos = nl + 1
		else
			line = string.sub(src, pos, len)
			pos = len + 1
		end
		if string.sub(line, -1) == "\r" then
			line = string.sub(line, 1, -2)
		end
		table.insert(lines, line)
	end
	if len > 0 and string.sub(src, -1) == "\n" then
		table.insert(lines, "")
	end
	return lines
end

local function is_blank(line: string): boolean
	return string.match(line, "^[ \t]*$") ~= nil
end

local function indent_cols(line: string): number
	local col = 0
	for i = 1, #line do
		local b = string.byte(line, i)
		if b == 32 then
			col += 1
		elseif b == 9 then
			col += 4 - (col % 4)
		else
			break
		end
	end
	return col
end

local function dedent_four(line: string): string
	local col = 0
	local i = 1
	local n = #line
	while i <= n and col < 4 do
		local b = string.byte(line, i)
		if b == 32 then
			col += 1
			i += 1
		elseif b == 9 then
			local step = 4 - (col % 4)
			if col + step > 4 then
				local rem = (col + step) - 4
				return string.rep(" ", rem) .. string.sub(line, i + 1)
			end
			col += step
			i += 1
		else
			break
		end
	end
	return string.sub(line, i)
end

local function interrupts_paragraph(line: string): boolean
	local trimmed = string.match(line, "^ ? ? ?(.*)$") or line
	if string.match(trimmed, "^%[%^[^%]\r\n]+%]:") then
		return true
	end
	if string.match(trimmed, "^#+[ \t]") or string.match(trimmed, "^#+$") then
		return true
	end
	if string.match(trimmed, "^```") or string.match(trimmed, "^~~~") then
		return true
	end
	if string.match(trimmed, "^>") then
		return true
	end
	if string.match(trimmed, "^%$%$") then
		return true
	end
	if string.match(trimmed, "^[-*+][ \t]") or string.match(trimmed, "^%d+[.)][ \t]") then
		return true
	end
	if string.match(trimmed, "^[-*_][ \t]*[-*_][ \t]*[-*_][ \t*-_]*$") then
		local ch = string.sub(trimmed, 1, 1)
		local only = string.gsub(trimmed, "[ \t]", "")
		if only == string.rep(ch, #only) then
			return true
		end
	end
	return false
end

local BACKTICK, TILDE, DOLLAR, SLASH, SPACE, TAB, LBRACKET, RBRACKET, CARET, LPAREN, RPAREN =
	96, 126, 36, 92, 32, 9, 91, 93, 94, 40, 41

local function blank_byte(b: number?): boolean
	return b == nil or b == SPACE or b == TAB or b == 10 or b == 13
end

local function digit_byte(b: number?): boolean
	return b ~= nil and b >= 48 and b <= 57
end

local function fence_open(line: string): (number?, number?)
	local lead = string.match(line, "^ ? ? ?") or ""
	local at = #lead + 1
	local mark = string.byte(line, at)
	if mark ~= BACKTICK and mark ~= TILDE then
		return nil, nil
	end
	local run = string.match(line, if mark == BACKTICK then "^`+" else "^~+", at) or ""
	if #run < 3 then
		return nil, nil
	end
	if mark == BACKTICK and string.find(line, "`", at + #run, true) then
		return nil, nil
	end
	return mark, #run
end

local function fence_close(line: string, mark: number, run: number): boolean
	local close = string.match(line, if mark == BACKTICK then "^ ? ? ?(`+)[ \t]*$" else "^ ? ? ?(~+)[ \t]*$")
	return close ~= nil and #close >= run
end

local function skip_code_span(line: string, i: number): number
	local run = string.match(line, "^`+", i) or "`"
	local rlen = #run
	local next_pos = i + rlen
	local close = string.find(line, run, next_pos, true)
	while close and string.byte(line, close + rlen) == BACKTICK do
		next_pos = close + rlen + 1
		close = string.find(line, run, next_pos, true)
	end
	return if close then close + rlen else i + rlen
end

local function count_unquoted_double_dollars(line: string): number
	local n = #line
	local i = 1
	local count = 0
	while i <= n do
		local b = string.byte(line, i)
		if b == SLASH then
			i += 2
		elseif b == BACKTICK then
			i = skip_code_span(line, i)
		elseif b == DOLLAR and string.byte(line, i + 1) == DOLLAR then
			count += 1
			i += 2
		else
			i += 1
		end
	end
	return count
end

local function rewrite_inline(line: string, on_ref: (raw_label: string) -> string?): string
	if not string.find(line, "[^", 1, true) then
		return line
	end
	local n = #line
	local out: { string } = {}
	local from = 1
	local i = 1
	local function flush(to_pos: number)
		if to_pos >= from then
			table.insert(out, string.sub(line, from, to_pos))
		end
	end

	while i <= n do
		local b = string.byte(line, i)
		if b == SLASH then
			local j = i
			while j <= n and string.byte(line, j) == SLASH do
				j += 1
			end
			local bs = j - i
			if bs % 2 == 1 and j <= n then
				i = j + 1
			else
				i = j
			end
		elseif b == BACKTICK then
			i = skip_code_span(line, i)
		elseif b == DOLLAR then
			if string.byte(line, i + 1) == DOLLAR then
				local close = string.find(line, "$$", i + 2, true)
				if close then
					i = close + 2
				else
					i += 2
				end
			elseif not blank_byte(string.byte(line, i + 1)) then
				local j = i + 1
				local found: number? = nil
				while j <= n do
					local c = string.byte(line, j)
					if c == SLASH then
						j += 2
					elseif c == DOLLAR then
						if not blank_byte(string.byte(line, j - 1)) and not digit_byte(string.byte(line, j + 1)) then
							found = j
						end
						break
					else
						j += 1
					end
				end
				if found then
					i = found + 1
				else
					i += 1
				end
			else
				i += 1
			end
		elseif b == RBRACKET and string.byte(line, i + 1) == LPAREN then
			-- Skip inline link destination `](...)` so `[^1]` inside a URL is never rewritten.
			local j = i + 2
			local depth = 1
			while j <= n and depth > 0 do
				local c = string.byte(line, j)
				if c == SLASH then
					j += 2
				elseif c == LPAREN then
					depth += 1
					j += 1
				elseif c == RPAREN then
					depth -= 1
					j += 1
				else
					j += 1
				end
			end
			i = j
		elseif b == LBRACKET and string.byte(line, i + 1) == CARET then
			local j = i + 2
			local close: number? = nil
			while j <= n do
				local c = string.byte(line, j)
				if c == SLASH then
					j += 2
				elseif c == LBRACKET or c == 10 or c == 13 then
					break
				elseif c == RBRACKET then
					close = j
					break
				else
					j += 1
				end
			end
			if close then
				local after = string.byte(line, close + 1)
				local is_ref_link = after == LBRACKET and string.byte(line, close + 2) ~= CARET
				if after ~= LPAREN and not is_ref_link then
					local raw_label = string.sub(line, i + 2, close - 1)
					local replacement = on_ref(raw_label)
					if replacement then
						flush(i - 1)
						table.insert(out, replacement)
						i = close + 1
						from = i
						continue
					end
				end
				i = close + 1
			else
				i += 2
			end
		else
			i += 1
		end
	end

	if from == 1 then
		return line
	end
	flush(n)
	return table.concat(out)
end

local function rewrite_block_text(text: string, on_ref: (raw_label: string) -> string?): string
	if not string.find(text, "[^", 1, true) then
		return text
	end
	local lines = split_lines(text)
	local out = table.create(#lines)
	local active_fence_mark: number? = nil
	local active_fence_run = 0
	local in_math_block = false
	local prev_blank = true
	local in_indented_code = false
	local in_list_context = false
	for i, line in lines do
		if active_fence_mark then
			out[i] = line
			if fence_close(line, active_fence_mark, active_fence_run) then
				active_fence_mark = nil
				active_fence_run = 0
			end
			prev_blank = false
			in_indented_code = false
		elseif in_math_block then
			out[i] = line
			if count_unquoted_double_dollars(line) % 2 == 1 then
				in_math_block = false
			end
			prev_blank = false
			in_indented_code = false
		elseif is_blank(line) then
			out[i] = line
			prev_blank = true
		else
			local indent = indent_cols(line)
			if (prev_blank or in_indented_code) and indent >= 4 and not in_list_context then
				out[i] = line
				in_indented_code = true
				prev_blank = false
			else
				in_indented_code = false
				local fmark, frun = fence_open(line)
				if fmark and frun then
					out[i] = line
					active_fence_mark = fmark
					active_fence_run = frun
					prev_blank = false
					in_list_context = false
				elseif count_unquoted_double_dollars(line) % 2 == 1 then
					out[i] = line
					in_math_block = true
					prev_blank = false
					in_list_context = false
				else
					if string.match(line, "^ ? ? ?[-*+][ \t]") or string.match(line, "^ ? ? ?%d+[.)][ \t]") then
						in_list_context = true
					elseif indent < 2 then
						in_list_context = false
					end
					out[i] = rewrite_inline(line, on_ref)
					prev_blank = false
				end
			end
		end
	end
	return table.concat(out, "\n")
end

function M.extract(src: string): Extracted?
	if not string.find(src, "[^", 1, true) then
		return nil
	end

	local lines = split_lines(src)
	local num_lines = #lines

	type RawDef = {
		label: string,
		body: string,
		from_line: number,
		to_line: number,
	}

	type DefSpan = {
		key: string,
		from_line: number,
		to_line: number,
		duplicate: boolean,
	}

	local defs: { [string]: RawDef } = {}
	local line_span: { [number]: DefSpan } = {}
	local protected_line: { [number]: boolean } = {}
	local link_def_lines: { string } = {}
	local active_fence_mark: number? = nil
	local active_fence_run = 0
	local in_math_block = false
	local prev_blank = true
	local in_indented_code = false
	local in_list_context = false

	local idx = 1
	while idx <= num_lines do
		local line = lines[idx]

		if active_fence_mark then
			protected_line[idx] = true
			if fence_close(line, active_fence_mark, active_fence_run) then
				active_fence_mark = nil
				active_fence_run = 0
			end
			prev_blank = false
			in_indented_code = false
			idx += 1
			continue
		end

		if in_math_block then
			protected_line[idx] = true
			if count_unquoted_double_dollars(line) % 2 == 1 then
				in_math_block = false
			end
			prev_blank = false
			in_indented_code = false
			idx += 1
			continue
		end

		if is_blank(line) then
			prev_blank = true
			idx += 1
			continue
		end

		local indent = indent_cols(line)
		if (prev_blank or in_indented_code) and indent >= 4 and not in_list_context then
			protected_line[idx] = true
			in_indented_code = true
			prev_blank = false
			idx += 1
			continue
		end
		in_indented_code = false

		local fmark, frun = fence_open(line)
		if fmark and frun then
			protected_line[idx] = true
			active_fence_mark = fmark
			active_fence_run = frun
			prev_blank = false
			in_list_context = false
			idx += 1
			continue
		end

		if count_unquoted_double_dollars(line) % 2 == 1 then
			protected_line[idx] = true
			in_math_block = true
			prev_blank = false
			in_list_context = false
			idx += 1
			continue
		end

		local raw_label, first_rest = string.match(line, "^ ? ? ?%[%^([^%]\r\n]+)%]:[ \t]*(.*)$")
		local key = if raw_label then normalize_label(raw_label) else nil
		if raw_label and key then
			local body_parts: { string } = {}
			if first_rest and first_rest ~= "" then
				table.insert(body_parts, first_rest)
			end
			local end_line = idx
			local j = idx + 1
			local prev_nonblank = first_rest ~= nil and first_rest ~= ""
			while j <= num_lines do
				local next_line = lines[j]
				if is_blank(next_line) then
					local k = j + 1
					while k <= num_lines and is_blank(lines[k]) do
						k += 1
					end
					if k <= num_lines and indent_cols(lines[k]) >= 4 then
						for _b = j, k - 1 do
							table.insert(body_parts, "")
						end
						table.insert(body_parts, dedent_four(lines[k]))
						end_line = k
						j = k + 1
						prev_nonblank = true
					else
						break
					end
				elseif indent_cols(next_line) >= 4 then
					table.insert(body_parts, dedent_four(next_line))
					end_line = j
					j += 1
					prev_nonblank = true
				elseif prev_nonblank and not interrupts_paragraph(next_line) then
					table.insert(body_parts, next_line)
					end_line = j
					j += 1
				else
					break
				end
			end

			local duplicate = defs[key] ~= nil
			if not duplicate then
				defs[key] = {
					label = raw_label,
					body = table.concat(body_parts, "\n"),
					from_line = idx,
					to_line = end_line,
				}
			end
			local span: DefSpan = {
				key = key,
				from_line = idx,
				to_line = end_line,
				duplicate = duplicate,
			}
			for l = idx, end_line do
				line_span[l] = span
			end
			prev_blank = false
			in_list_context = false
			idx = end_line + 1
		else
			if string.match(line, "^ ? ? ?[-*+][ \t]") or string.match(line, "^ ? ? ?%d+[.)][ \t]") then
				in_list_context = true
			elseif indent < 2 then
				in_list_context = false
			end
			if string.match(line, "^ ? ? ?%[[^%^%]\r\n][^%]\r\n]*%]:") then
				protected_line[idx] = true
				table.insert(link_def_lines, line)
				if idx + 1 <= num_lines and string.match(lines[idx + 1], "^[ \t]*[\"'%(]") then
					table.insert(link_def_lines, lines[idx + 1])
				end
			end
			prev_blank = false
			idx += 1
		end
	end

	if next(defs) == nil then
		return nil
	end

	local sentinel = unique_sentinel(src)
	local order: { FootnoteNote } = {}
	local assigned: { [string]: FootnoteNote } = {}

	local function resolve_ref(raw_label: string): string?
		local key = normalize_label(raw_label)
		local def = if key then defs[key] else nil
		if not def or not key then
			return nil
		end
		local entry = assigned[key]
		if not entry then
			entry = {
				n = #order + 1,
				label = def.label,
				body = def.body,
				refs = 0,
			}
			assigned[key] = entry
			table.insert(order, entry)
		end
		entry.refs += 1
		return `[{superscript(entry.n)}]({sentinel}{entry.n}:{entry.refs})`
	end

	local rewritten_body: { [number]: string } = {}
	for l = 1, num_lines do
		if not line_span[l] then
			if protected_line[l] then
				rewritten_body[l] = lines[l]
			else
				rewritten_body[l] = rewrite_inline(lines[l], resolve_ref)
			end
		end
	end

	-- Breadth-first expansion of nested footnote references (cycle-safe because
	-- `assigned[key]` is populated on first visit and never re-queued).
	local cursor = 1
	while cursor <= #order do
		local note = order[cursor]
		note.body = rewrite_block_text(note.body, resolve_ref)
		cursor += 1
	end

	local body_lines: { string } = {}
	local escaped_orphan = false
	local i = 1
	while i <= num_lines do
		local span = line_span[i]
		if span then
			if assigned[span.key] then
				i = span.to_line + 1
				table.insert(body_lines, "")
				table.insert(body_lines, "<!-- -->")
				table.insert(body_lines, "")
			else
				escaped_orphan = true
				local header = string.gsub(lines[span.from_line], "^( ? ? ?)%[%^", "%1\\[^", 1)
				table.insert(body_lines, header)
				for l = span.from_line + 1, span.to_line do
					table.insert(body_lines, lines[l])
				end
				i = span.to_line + 1
			end
		else
			table.insert(body_lines, rewritten_body[i])
			i += 1
		end
	end

	if #order == 0 and not escaped_orphan then
		return nil
	end

	local body_tasks: { number }? = nil
	if
		#order > 0
		and (
			string.find(src, "[ ]", 1, true)
			or string.find(src, "[x]", 1, true)
			or string.find(src, "[X]", 1, true)
		)
	then
		local raw_k = 0
		local fence_ch: string? = nil
		local b_tasks: { number } = {}
		local has_remap = false
		for l = 1, num_lines do
			local line = lines[l]
			local f = string.match(line, "^%s*([`~][`~][`~]+)")
			if f then
				if not fence_ch then
					fence_ch = string.sub(f, 1, 1)
				elseif string.sub(f, 1, 1) == fence_ch then
					fence_ch = nil
				end
			elseif not fence_ch then
				local span = line_span[l]
				local is_task = string.match(line, "^[%s>]*[-*+]%s+%[[ xX]%]") ~= nil
					or string.match(line, "^[%s>]*%d+[.)]%s+%[[ xX]%]") ~= nil
				if is_task then
					raw_k += 1
					if span and assigned[span.key] then
						has_remap = true
						if not span.duplicate then
							local note = assigned[span.key]
							if not note.tasks then
								note.tasks = {}
							end
							table.insert(note.tasks :: { number }, raw_k)
						end
					else
						table.insert(b_tasks, raw_k)
					end
				elseif span and assigned[span.key] and not span.duplicate and l == span.from_line then
					-- A task directly on the `[^label]: - [ ] ...` header line isn't matched by
					-- `tick_task`'s line regex; mark it uneditable (0) so it never toggles another task.
					local rest = string.match(line, "^ ? ? ?%[%^[^%]\r\n]+%]:[ \t]*(.*)$") or ""
					if
						string.match(rest, "^[%s>]*[-*+]%s+%[[ xX]%]") ~= nil
						or string.match(rest, "^[%s>]*%d+[.)]%s+%[[ xX]%]") ~= nil
					then
						has_remap = true
						local note = assigned[span.key]
						if not note.tasks then
							note.tasks = {}
						end
						table.insert(note.tasks :: { number }, 0)
					end
				end
			end
		end
		if has_remap then
			body_tasks = b_tasks
		end
	end

	return {
		body = table.concat(body_lines, "\n"),
		notes = order,
		sentinel = sentinel,
		link_defs = table.concat(link_def_lines, "\n"),
		body_tasks = body_tasks,
	}
end

local function hydrate_runs(runs: { any }, sentinel: string): { any }
	local slen = #sentinel
	local out: { any }? = nil
	for i, r in runs do
		if r.a and string.sub(r.a, 1, slen) == sentinel then
			local n_str, occ_str = string.match(string.sub(r.a, slen + 1), "^(%d+):(%d+)$")
			if n_str and occ_str then
				if not out then
					out = table.clone(runs)
				end
				local copy = table.clone(r)
				copy.a = nil
				copy.fn = { n = tonumber(n_str) :: number, occ = tonumber(occ_str) :: number }
				;(out :: { any })[i] = copy
			end
		end
	end
	return out or runs
end

local function hydrate_blocks(list: { any }, sentinel: string): { any }
	local out: { any }? = nil
	local function set(i: number, b: any)
		if not out then
			out = table.clone(list)
		end
		;(out :: { any })[i] = b
	end
	for i, b in list do
		if b.t == "p" or b.t == "h" then
			local s = hydrate_runs(b.s, sentinel)
			if s ~= b.s then
				local copy = table.clone(b)
				copy.s = s
				set(i, copy)
			end
		elseif b.t == "ul" or b.t == "ol" then
			local items: { any }? = nil
			for j, item in b.items do
				local next_item = hydrate_blocks(item, sentinel)
				if next_item ~= item then
					if not items then
						items = table.clone(b.items)
					end
					;(items :: { any })[j] = next_item
				end
			end
			if items then
				local copy = table.clone(b)
				copy.items = items
				set(i, copy)
			end
		elseif b.t == "quote" then
			local next_b = hydrate_blocks(b.b, sentinel)
			if next_b ~= b.b then
				local copy = table.clone(b)
				copy.b = next_b
				set(i, copy)
			end
		elseif b.t == "table" then
			local head: { any }? = nil
			for c, cell in b.head do
				local next_cell = hydrate_runs(cell, sentinel)
				if next_cell ~= cell then
					if not head then
						head = table.clone(b.head)
					end
					;(head :: { any })[c] = next_cell
				end
			end
			local rows: { any }? = nil
			for ri, row in b.rows do
				local next_row: { any }? = nil
				for c, cell in row do
					local next_cell = hydrate_runs(cell, sentinel)
					if next_cell ~= cell then
						if not next_row then
							next_row = table.clone(row)
						end
						;(next_row :: { any })[c] = next_cell
					end
				end
				if next_row then
					if not rows then
						rows = table.clone(b.rows)
					end
					;(rows :: { any })[ri] = next_row
				end
			end
			if head or rows then
				local copy = table.clone(b)
				if head then
					copy.head = head
				end
				if rows then
					copy.rows = rows
				end
				set(i, copy)
			end
		elseif b.t == "footnote" then
			local next_blocks = hydrate_blocks(b.blocks, sentinel)
			if next_blocks ~= b.blocks then
				local copy = table.clone(b)
				copy.blocks = next_blocks
				set(i, copy)
			end
		end
	end
	return out or list
end

function M.hydrate(list: { any }, sentinel: string): { any }
	return hydrate_blocks(list, sentinel)
end

return M
