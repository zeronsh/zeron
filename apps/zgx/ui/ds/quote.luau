local M = {}

export type Quote = { text: string, who: string, from: string? }

local EXCERPT = 72

function M.excerpt(text: string, most: number?): string
	local line = string.gsub(string.gsub(text, "%s+", " "), "^ ", "")
	line = string.gsub(line, " $", "")
	local limit = most or EXCERPT
	if utf8.len(line) == nil or (utf8.len(line) :: number) <= limit then
		return line
	end
	local cut = string.sub(line, 1, (utf8.offset(line, limit + 1) :: number) - 1)
	local word = string.match(cut, "^(.*%S)%s+%S*$")
	return `{word or cut}…`
end

function M.flat(text: string): string
	local line = string.gsub(string.gsub(text, "%s+", " "), "^ ", "")
	return string.sub(line, 1, 240)
end

function M.lead(selected: string, source: string): string
	local head = string.match(selected, "^[^\n]+")
	if not head then
		return ""
	end
	local at = string.find(source, string.sub(head, 1, 12), 1, true)
	if not at then
		return ""
	end
	local from = at
	while from > 1 and string.match(string.sub(source, from - 1, from - 1), "[%w_'\128-\255]") do
		from -= 1
	end
	return string.sub(source, from, at - 1)
end

function M.line(q: Quote): string
	return `> {q.who}: {M.excerpt(q.text)}`
end

function M.add(draft: string, line: string): string
	local base = string.gsub(draft, "%s+$", "")
	if base == "" then
		return `{line}\n\n`
	end
	return `{base}\n\n{line}\n\n`
end

function M.kept(draft: string, quotes: { [string]: string }): { [string]: string }
	local out = {}
	for line, text in quotes do
		if string.find(draft, line, 1, true) then
			out[line] = text
		end
	end
	return out
end

function M.expand(draft: string, quotes: { [string]: string }): string
	local out = draft
	for line, text in quotes do
		local at, to = string.find(out, line, 1, true)
		if at and to then
			local who = string.match(line, "^> (.-): ") or ""
			local body = string.gsub(string.gsub(text, "%s+$", ""), "\n", "\n> ")
			out = `{string.sub(out, 1, at - 1)}> {who}:\n> {body}{string.sub(out, to + 1)}`
		end
	end
	return out
end

function M.chip(q: Quote, id: string): { [string]: any }
	return { id = id, kind = "annotation", name = q.who, meta = M.flat(q.text), quote = q.text, from = q.from }
end

M.HEADER = "Selected from this conversation:"

function M.where(q: Quote): string
	return if q.from then `{q.who}, {q.from}` else q.who
end

function M.with_quotes(text: string, quotes: { Quote }): string
	if #quotes == 0 then
		return text
	end
	local lines: { string } = {}
	for _, q in quotes do
		local body = string.gsub(string.gsub(q.text, "%s+$", ""), "\n", "\n  ")
		table.insert(lines, `- {M.where(q)}: {body}`)
	end
	local block = `{M.HEADER}\n{table.concat(lines, "\n")}`
	return if string.find(text, "%S") then `{text}\n\n{block}` else block
end

function M.same(a: Quote, b: Quote): boolean
	return a.text == b.text and a.who == b.who and a.from == b.from
end

return M
