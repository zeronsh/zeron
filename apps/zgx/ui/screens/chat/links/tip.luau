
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

local function dir_of(path: string, raw: string): string
	local written = string.gsub(string.gsub(raw, "#L%d+.*$", ""), ":%d+[%-:]?%d*$", "")
	written = string.gsub(written, "^%./", "")
	local tail = "/" .. written
	if written ~= "" and #path > #tail and string.sub(path, -#tail) == tail then
		return string.sub(path, 1, #path - #tail)
	end
	return string.match(path, "^(.*)/[^/]+/?$") or ""
end

function M.chat(id: string): string
	local found = ChatLinks.listed(id)
	if found == nil then
		return said("chat.links.tip.chat_gone")
	end
	return if found and string.find(found.title, "%S") then ChatLinks.title(found.title) else said("chat.chat_links.untitled")
end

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
