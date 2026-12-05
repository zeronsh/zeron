--!strict

local M = {}

export type Line = { title: string, detail: string?, risky: boolean, icon: string }

local function s(key: string, args: { [string]: any }?): string
	return ui.t(key, args):get()
end

local THREE = { "internet", "files", "programs" }

local NAMED: { [string]: string } = {
	internet = "internet",
	files = "files",
	programs = "programs",
	network = "internet",
	github = "internet",
	["github.write"] = "internet",
	web = "internet",
	["files.read"] = "files",
	commands = "programs",
	native = "programs",
	service = "programs",
}

function M.mapped(list: { any }?): { string }
	local seen: { [string]: boolean } = {}
	for _, p in list or {} do
		if type(p) == "string" and NAMED[p] then
			seen[NAMED[p]] = true
		end
	end
	local out: { string } = {}
	for _, p in THREE do
		if seen[p] then
			table.insert(out, p)
		end
	end
	return out
end

local function line(risky: boolean, icon: string, title: string, detail: string?, args: (() -> { [string]: any })?): Line
	return setmetatable({ risky = risky, icon = icon }, {
		__index = function(_, field: string): string?
			if field == "title" then
				return s(title, if args then args() else nil)
			elseif field == "detail" and detail ~= nil then
				return s(detail :: string, if args then args() else nil)
			end
			return nil
		end,
	}) :: any
end

function M.permission(item: any, permission: string): Line?
	local p = NAMED[permission]
	if p == "internet" then
		return line(false, "global", "plugins.words.permission.internet.title")
	elseif p == "files" then
		return line(false, "folder", "plugins.words.permission.files.title")
	elseif p == "programs" then
		local on = (item :: any).on_device
		return line(
			true,
			"terminal",
			if type(on) == "string" then "plugins.words.permission.programs.title_on" else "plugins.words.permission.programs.title",
			"plugins.words.permission.programs.detail",
			function()
				return { device = on }
			end
		)
	end
	return nil
end

function M.on_device(item: any, name: string): any
	return setmetatable({ on_device = name }, { __index = item })
end

function M.lines(item: any, permissions: { any }?): { Line }
	local calm: { Line } = {}
	local risky: { Line } = {}
	for _, p in M.mapped(permissions) do
		local l = M.permission(item, p)
		if l then
			table.insert(if l.risky then risky else calm, l)
		end
	end
	for _, l in risky do
		table.insert(calm, l)
	end
	return calm
end

function M.author(item: any): string
	local a = item.author or {}
	if a.kind == "zeron" then
		return s("plugins.words.author.zeron")
	elseif a.kind == "you" then
		return s("plugins.words.author.you")
	elseif a.kind == "verified" and a.username then
		return s("plugins.words.author.verified", { username = a.username })
	end
	return M.from(item.source) or s("plugins.words.author.unknown")
end

function M.unverified(item: any): boolean
	if type(item) ~= "table" or item.builtin or item.own then
		return false
	end
	local a = item.author
	return type(a) == "table" and a.kind == "unknown"
end

function M.where(source: any): string?
	if type(source) ~= "table" or type(source.url) ~= "string" or source.url == "" then
		return nil
	end
	local w = string.gsub(source.url, "^https?://", "")
	w = string.gsub(w, "%.git$", "")
	w = string.gsub(w, "/$", "")
	return w
end

function M.from(source: any): string?
	local w = M.where(source)
	if w then
		return s("plugins.words.from", { where = w })
	elseif type(source) == "table" and source.kind == "file" then
		return s("plugins.words.from_file")
	end
	return nil
end

function M.about(item: any): string
	if item.failed then
		return s("plugins.words.about.failed", { reason = item.failed })
	elseif item.status == "broken" then
		return item.error or s("plugins.words.about.broken")
	elseif item.status == "tampered" then
		return s("plugins.words.about.tampered")
	elseif item.status == "pending" then
		if item.allowed and #item.allowed > 0 then
			return s("plugins.words.about.asks_more")
		end
		return s("plugins.words.about.waiting")
	end
	return if item.description and item.description ~= "" then item.description else s("plugins.words.about.no_description")
end

function M.grants(item: any): string?
	if not item.builtin or item.failed or (item.status ~= nil and item.status ~= "on" and item.status ~= "off") then
		return nil
	end
	local can: { string } = {}
	for _, line in M.lines(item, item.allowed or item.permissions) do
		table.insert(can, string.lower(string.sub(line.title, 1, 1)) .. string.sub(line.title, 2))
	end
	return if #can > 0 then s("plugins.words.grants", { list = table.concat(can, s("plugins.words.list_sep")) }) else nil
end

local FAILURES: { [string]: boolean } = {
	not_a_package = true,
	unsigned = true,
	tampered = true,
	bad_signature = true,
	too_big = true,
	bad_file = true,
	git_missing = true,
	git_timeout = true,
	repo_unreadable = true,
	ref_not_found = true,
	no_manifest = true,
	rate_limited = true,
	github_unreachable = true,
	release_not_found = true,
	no_package = true,
	download_failed = true,
	not_a_link = true,
	https_only = true,
	other_signer = true,
	new_signer = true,
	installed_unsigned = true,
	not_newer = true,
	different_plugin = true,
	up_to_date = true,
	no_source = true,
}

function M.failure(message: string): string
	local reason = string.match(message, "^([%l_]+): ")
	if reason and FAILURES[reason] then
		return s("plugins.failure." .. reason)
	end
	return message
end

local function reason_words(message: string): string
	return (string.gsub(M.failure(message), "[%.。]$", ""))
end

function M.update(item: any): string?
	local update = item.update
	if type(update) ~= "table" or item.builtin then
		return nil
	end
	local version = if type(update.version) == "string" and update.version ~= "" then update.version else nil
	if type(update.refused) == "string" then
		return if version
			then s("plugins.words.update.refused", { version = version, reason = reason_words(update.refused) })
			else s("plugins.words.update.refused_unversioned", { reason = reason_words(update.refused) })
	end
	local function said(list: { string }?): string?
		local out: { string } = {}
		for _, line in M.lines(item, list or {}) do
			table.insert(out, string.lower(string.sub(line.title, 1, 1)) .. string.sub(line.title, 2))
		end
		return if #out > 0 then table.concat(out, s("plugins.words.list_sep")) else nil
	end
	local parts = {
		if version then s("plugins.words.update.available", { version = version }) else s("plugins.words.update.available_unversioned"),
	}
	local added = said(update.added)
	if added then
		table.insert(parts, s("plugins.words.update.added", { list = added }))
	end
	local removed = said(update.removed)
	if removed then
		table.insert(parts, s("plugins.words.update.removed", { list = removed }))
	end
	return table.concat(parts, " ")
end

local HUES = { "indigo", "rose", "sky", "emerald", "amber", "violet", "orange", "teal" }
function M.tile(p: any, size: number): Node
	local ds = require("@ds")
	local svg = p.icon_svg
	if type(svg) == "string" and svg ~= "" then
		local g = math.floor(size * 0.58 + 0.5)
		return ds.Tile {
			label = p.name,
			size = size,
			inside = ui.svg { code = svg, w = g, h = g, shrink = 0, tint = "$text.primary", aria_hidden = true },
		}
	end
	return ds.Tile { label = p.name, hue = M.hue(p.id), size = size }
end
function M.hue(id: string): string
	local n = 0
	for i = 1, #id do
		n = (n * 31 + string.byte(id, i)) % 9973
	end
	return HUES[n % #HUES + 1]
end

return M
