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
--   missing          "Not found in <the folder's name>"
--   chat             its title as it is now ("This chat isn't here any
--                    more…" when it isn't listed)
--   anything else    nil: no tooltip
--
--   Tip.text(r, ctx, raw) -> string?
--   Tip.chat(id) -> string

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
		return said("chat.links.tip.missing", { root = name })
	elseif kind == "chat" and r.chat then
		return M.chat(r.chat.id)
	end
	return nil
end

return M
