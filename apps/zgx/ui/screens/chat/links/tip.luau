-- What a link's tooltip says (plan §7.2), from what it resolved to. One or
-- two lines in a string: the first is what the link names, the second (after
-- a line break) a quieter word on how it was found, for a view that dims it.
--
--   workspace_file   src/chat.rs:42 (its path in the folder, its line);
--                    when it wasn't found where it was written: how
--                    ("Found by its name", "In apps/zgx, the folder the
--                    agent moved to", "Without the folder it repeated")
--   workspace_dir    src/
--   outside_file     the whole path, "Outside this chat's folder · opens in
--                    its default app"
--                    (on another device: only that it is outside)
--   remote_outside   the whole path, "Outside this chat's folder"
--   ambiguous        "N files match · click to choose"
--   missing          "Not found in <the folder's name>" ("Looking through
--                    <the folder's name>…" while the host's index of it is
--                    being built: it can't say yet)
--   chat             its title as it is now ("This chat isn't here any
--                    more…" when it isn't listed)
--   anything else    nil: no tooltip
--
-- A web link's (plan §7b) is made from the link alone, with no host to ask:
-- its destination on the first line (its host and port: a view sets it in
-- bold), the whole address on the second, and a third where localhost goes
-- somewhere else for its chat ("→ preview web", "On Build box, not this Mac").
-- It is always there when the words of the link aren't its address (a
-- `[docs](https://evil.example)`).
--
--   Tip.text(r, ctx, raw) -> string?
--   Tip.chat(id) -> string
--   Tip.web(url, label?, extra?) -> string?

local Links = require("@ds/links")
local ChatLinks = require("@app/screens/chat/chat_links")
local api = require("@app/screens/chat/links/api")

local M = {}

local function said(key: string, args: { [string]: any }?): string
	return ui.t(key, args):get()
end

local function with_line(path: string, r: api.Resolution): string
	return if r.line then `{path}:{r.line}` else path
end

-- The folder a path was found in, from what was written: `apps/zgx` for
-- `apps/zgx/src/chat.rs` written `src/chat.rs:3` (its position set aside).
local function dir_of(path: string, raw: string): string
	local written = string.gsub(string.gsub(raw, "#L%d+.*$", ""), ":%d+[%-:]?%d*$", "")
	written = string.gsub(written, "^%./", "")
	local tail = "/" .. written
	if written ~= "" and #path > #tail and string.sub(path, -#tail) == tail then
		return string.sub(path, 1, #path - #tail)
	end
	return string.match(path, "^(.*)/[^/]+/?$") or ""
end

-- A chat's tooltip: its title now, or why there is none.
function M.chat(id: string): string
	local found = ChatLinks.listed(id)
	if found == nil then
		return said("chat.links.tip.chat_gone")
	end
	return if found and string.find(found.title, "%S") then ChatLinks.title(found.title) else said("chat.chat_links.untitled")
end

-- A web link's tooltip: destination, address, what localhost goes to
-- (`extra`). nil for a link that isn't a web one, and for one whose words
-- are its address when localhost goes nowhere else.
function M.web(url: string, label: string?, extra: string?): string?
	local dest = Links.destination(url)
	if not dest or not string.find(url, "^%a[%w+.%-]*://") then
		return nil
	end
	local written = if label then string.match(label, "^%s*(.-)%s*$") else nil
	if extra == nil and written ~= nil and (written == url or written == dest) then
		return nil
	end
	local lines = { dest, url }
	if extra then
		table.insert(lines, extra)
	end
	return table.concat(lines, "\n")
end

function M.text(r: api.Resolution, ctx: any, raw: string): string?
	local kind, path = r.kind, r.path
	if kind == "workspace_file" and path then
		local line = with_line(path, r)
		if r.how == "search" then
			return `{line}\n{said("chat.links.tip.by_name")}`
		elseif r.how == "agent_dir" then
			return `{line}\n{said("chat.links.tip.agent_dir", { dir = dir_of(path, raw) })}`
		elseif r.how == "stripped" then
			return `{line}\n{said("chat.links.tip.stripped")}`
		end
		return line
	elseif kind == "workspace_dir" and path then
		return `{(string.gsub(path, "/+$", ""))}/`
	elseif kind == "outside_file" and path then
		local line = with_line(path, r)
		return `{line}\n{said(if ctx.here == true then "chat.links.tip.outside" else "chat.links.tip.outside_remote")}`
	elseif kind == "remote_outside" and path then
		return `{with_line(path, r)}\n{said("chat.links.tip.outside_remote")}`
	elseif kind == "ambiguous" then
		return said("chat.links.tip.ambiguous", { n = #(r.candidates or {}) })
	elseif kind == "missing" then
		local root = ctx.root
		local name = if root and root ~= "" then string.match(root, "([^/]+)/*$") or root else raw
		return said(if r.pending then "chat.links.tip.indexing" else "chat.links.tip.missing", { root = name })
	elseif kind == "chat" and r.chat then
		return M.chat(r.chat.id)
	end
	return nil
end

return M
