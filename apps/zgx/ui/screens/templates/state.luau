--!strict

local palettes = require("@ds/palettes")

local M = {}

export type Template = {
	id: string,
	name: string,
	description: string?,
	author: string?,
	version: string?,
	zeron_version: string?,
	builtin: boolean,
	active: boolean,
	status: string,
	error: string?,
	imported: { key: string, author: any, source: any? }?,
	update: { version: string, refused: string? }?,
	look: Look?,
}
export type Scheme = { theme: { type: string?, extends: string?, tokens: any }?, palette: any?, tokens: any? }
export type Look = { stamp: string, light: Scheme?, dark: Scheme? }
export type Pending = { pending: string, name: string, source: string?, files: number?, ignored: { string }?, here: boolean? }
export type Now = { state: string, active: string?, dir: string?, list: { Template }?, pending: { Pending }? }

M.now = ui.shared("templates", { state = "loading" } :: Now)

M.list = ui.computed(function(): { Template }
	return M.now:get().list or {}
end)

M.pending = ui.computed(function(): { Pending }
	return M.now:get().pending or {}
end)

local registered: { [string]: string } = {}
local function register(name: string, stamp: string, spec: any)
	if registered[name] ~= stamp then
		registered[name] = stamp
		ui.theme.register(spec)
	end
end

local function wear(id: string, look: Look, base: { light: string, dark: string }): { string }
	local names = {}
	for _, scheme in { "light", "dark" } do
		local entry = (look :: any)[scheme] :: Scheme?
		if entry then
			local name = `preview-{id}-{scheme}`
			local under = (base :: any)[scheme]
			local values = if entry.tokens then palettes.template_tokens({ tokens = entry.tokens }) else nil
			if entry.theme then
				local file = if entry.palette or values then `{name}-file` else name
				local theme = entry.theme :: any
				register(file, look.stamp, { name = file, type = theme.type or scheme, extends = theme.extends or `zgx-{scheme}`, tokens = theme.tokens or {} })
				under = file
			end
			if entry.palette then
				local layer = if values then `{name}-palette` else name
				local p = table.clone(entry.palette)
				p.kind = scheme
				register(layer, look.stamp, { name = layer, type = scheme, extends = under, tokens = (palettes.tokens(p)) or {} })
				under = layer
			end
			if values then
				if not pcall(register, name, look.stamp, { name = name, type = scheme, extends = under, tokens = values }) then
					registered[name] = nil
					register(name, look.stamp, { name = name, type = scheme, extends = under, tokens = {} })
				end
			elseif not entry.theme and not entry.palette then
				continue
			end
			table.insert(names, name)
		end
	end
	return names
end

M.previews = ui.state("templates_previews", {} :: { [string]: { string } })
ui.effect(function()
	local list = M.list:get()
	local own = { light = "zeron-light", dark = "zeron-dark" }
	local out: { [string]: { string } } = {}
	for _, t in list do
		if t.id == "zeron" and t.look then
			local names = wear(t.id, t.look, own)
			if #names == 2 then
				own = { light = names[1], dark = names[2] }
			end
		end
	end
	for _, t in list do
		local names = if t.look and t.id ~= "zeron" then wear(t.id, t.look, own) else {}
		out[t.id] = if #names > 0 then names else { own.light, own.dark }
	end
	M.previews:set(out)
end)

function M.yours(t: Template): boolean
	if t.builtin then
		return false
	end
	if t.imported then
		return t.imported.author ~= nil and t.imported.author.kind == "you"
	end
	return t.author == nil or t.author == "" or t.author == "you"
end

function M.use(id: string): any
	return ui.call("templates.use", id)
end

function M.create(name: string): any
	return ui.call("templates.create", name)
end

function M.duplicate(id: string): any
	return ui.call("templates.duplicate", id)
end

function M.delete(id: string): any
	return ui.call("templates.delete", id)
end

function M.export(id: string, path: string): any
	return ui.call("templates.export", { id = id, path = path })
end

function M.import(from: string | { path: string?, url: string? }): any
	return ui.call("templates.import", from)
end

function M.check_updates(): any
	return ui.call("templates.check_updates", nil)
end

function M.update(id: string): any
	return ui.call("templates.update", id)
end

function M.review(name: string)
	ui.invoke("templates.review", name)
end

function M.open_folder(id: string)
	ui.invoke("templates.open_folder", id)
end

return M
