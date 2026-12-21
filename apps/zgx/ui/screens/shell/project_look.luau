-- A project's tile, as every screen draws it (ds/tile): its hue, and what stands on it.

local sessions = require("@account/sessions")
local projects = require("@account/projects")
local default = require("@app/screens/shell/project_default")

local M = {}

export type Look = { hue: string, emoji: string?, src: string? }

M.HUES = { "violet", "indigo", "blue", "sky", "cyan", "teal", "emerald", "lime", "amber", "orange", "rose", "pink" }

local by_id = ui.computed(function(): { [string]: sessions.Project }
	local out: { [string]: sessions.Project } = {}
	for _, p in sessions.projects:get() do
		out[p.id] = p
	end
	return out
end)

function M.hue(id: string): string
	local p = by_id:get()[id]
	return if p then default.hue(p) else default.hue_of(id)
end

local files = ui.state("project_look_files", {} :: { [string]: string | false })
local artworks = ui.state("project_look_artwork", {} :: { [string]: string | false })
local asking: { [string]: boolean } = {}

local answers: { { map: State<{ [string]: string | false }>, key: string, value: string | false, asked: string } } = {}
local function write_answers()
	if #answers == 0 then
		return
	end
	local got = answers
	answers = {}
	local maps: { [any]: { [string]: string | false } } = {}
	for _, a in got do
		local next = maps[a.map]
		if not next then
			next = table.clone(a.map:peek())
			maps[a.map] = next
		end
		next[a.key] = a.value
		asking[a.asked] = nil
	end
	for map, next in maps do
		(map :: any):set(next)
	end
end
local writing = false
local function with(map: State<{ [string]: string | false }>, key: string, value: string | false, asked: string, soon: boolean?)
	table.insert(answers, { map = map, key = key, value = value, asked = asked })
	if soon then
		ui.after(0, write_answers)
	elseif not writing then
		writing = true
		ui.after(100, function()
			writing = false
			write_answers()
		end)
	end
end

local function want_file(url: string)
	if files:peek()[url] ~= nil or asking[url] then
		return
	end
	asking[url] = true
	local ok = pcall(function()
		projects.icon_file(url):after(function(path: any)
			with(files, url, if type(path) == "string" and path ~= "" then path else false, url, true)
		end, function()
			with(files, url, false, url, true)
		end)
	end)
	if not ok then
		asking[url] = nil
	end
end

type Source = { key: string, copies: { sessions.Project } }
local sources = ui.computed(function(): { [string]: Source }
	local all = sessions.projects:get()
	local grouped = default.group_copies(all)
	local out: { [string]: Source } = {}
	for _, p in all do
		local copies = grouped[p.id] or { p }
		out[p.id] = { key = `{default.key(p)}@{copies[1].id}`, copies = copies }
	end
	return out
end)
local function source_of(p: sessions.Project): Source
	return sources:get()[p.id] or { key = p.id, copies = { p } }
end

local function want_artwork(p: sessions.Project)
	local source = source_of(p)
	local key, asked = source.key, `art:{source.key}`
	if artworks:peek()[key] ~= nil or asking[asked] then
		return
	end
	asking[asked] = true
	local function try(i: number)
		local copy = source.copies[i]
		if not copy then
			with(artworks, key, false, asked)
			return
		end
		local ok = pcall(function()
			projects.artwork(copy, function(src: string?)
				if src then
					with(artworks, key, src, asked)
				else
					try(i + 1)
				end
			end)
		end)
		if not ok then
			try(i + 1)
		end
	end
	try(1)
end

ui.effect(function()
	if sessions.state:get() ~= "ready" then
		return
	end
	for _, p in sessions.projects:get() do
		local icon = p.icon
		if icon and icon.image then
			want_file(icon.image)
		elseif not (icon and icon.emoji) then
			want_artwork(p)
		end
	end
end)

function M.file(url: string?): string?
	if not url or url == "" then
		return nil
	end
	local f = files:get()[url]
	if f == nil then
		want_file(url)
	end
	return if f then f else nil
end

function M.artwork(p: sessions.Project): string?
	local a = artworks:get()[source_of(p).key]
	if a == nil then
		want_artwork(p)
	end
	return if a then a else nil
end

function M.of(p: sessions.Project): Look
	local icon = p.icon
	local hue = (icon and icon.hue) or default.hue(p)
	if icon and icon.image then
		return { hue = hue, src = M.file(icon.image) }
	elseif icon and icon.emoji then
		return { hue = hue, emoji = icon.emoji }
	end
	return { hue = hue, src = M.artwork(p) }
end

function M.by_id(id: string?): Look?
	if not id then
		return nil
	end
	local p = by_id:get()[id]
	return if p then M.of(p) else nil
end

return M
