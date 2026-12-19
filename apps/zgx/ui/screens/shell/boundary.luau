-- Where one screen ends and the window goes on: each part of the main window (the sidebar, the title bar, the page; in the page, the chat page, the files pane, se

local ds = require("@ds")
local locale = require("@ds/locale")

local M = {}

M.failures = ui.state("shell_failures", {} :: { [string]: string })

local function failed(module: string, why: string?)
	if M.failures:peek()[module] == why then
		return
	end
	local now = table.clone(M.failures:peek())
	now[module] = why
	M.failures:set(now)
end

function M.load(module: string): (any, string?)
	local ok, found = pcall(function()
		return (require :: any)(module)
	end)
	if ok then
		failed(module, nil)
		return found, nil
	end
	local why = tostring(found)
	print(`zeron-zgx: {module} didn't load: {why}`)
	failed(module, why)
	return nil, why
end

M.fallbacks = {} :: { (module: string, why: string) -> Node? }
function M.on_fail(f: (module: string, why: string) -> Node?)
	table.insert(M.fallbacks, f)
end

local function instead(name: Name, module: string, why: string): Node
	for _, f in M.fallbacks do
		local ok, node = pcall(f, module, why)
		if ok and node ~= nil then
			return node
		end
	end
	return M.Failed { name = name, error = why }
end

export type Name = string | () -> string
export type FailedProps = { name: Name, error: string?, [any]: any }

function M.named(key: string): () -> string
	return function(): string
		return locale.s(key)
	end
end

function M.Failed(props: FailedProps): Node
	return ui.column {
		w_full = true,
		h_full = true,
		min_w = 0,
		items = "center",
		justify = "center",
		p = "$space.4",
		ds.EmptyState {
			icon = "danger-triangle",
			title = ui.t("shell.boundary.failed.title", { name = props.name }) :: any,
			body = ui.t("shell.boundary.failed.body") :: any,
		},
	}
end

local generations = ui.state("shell_boundary_generations", {} :: { [string]: number })
function M.rebuild(module: string)
	local now = table.clone(generations:peek())
	now[module] = (now[module] or 0) + 1
	generations:set(now)
end
M.mounted = ui.state("shell_boundary_mounted", {} :: { [string]: number })
local function count(module: string, by: number)
	local now = table.clone(M.mounted:peek())
	local n = (now[module] or 0) + by
	now[module] = if n > 0 then n else nil
	M.mounted:set(now)
end

type ScreenProps = { name: Name, module: string, build: (any) -> Node }
local Screen = ui.component(function(props: ScreenProps): Node
	local name, module = props.name, props.module
	count(module, 1)
	ui.on_cleanup(function()
		count(module, -1)
	end)
	local found, why = M.load(module)
	if found == nil then
		return instead(name, module, why or "it didn't load")
	end
	local ok, node = pcall(props.build, found)
	if ok then
		return node
	end
	local reason = tostring(node)
	print(`zeron-zgx: {module} didn't build: {reason}`)
	failed(module, reason)
	return instead(name, module, reason)
end)

function M.screen(name: Name, module: string, build: (any) -> Node, opts: { pass: boolean? }?): Node
	local function one(): Node
		return Screen { name = name, module = module, build = build }
	end
	if opts and opts.pass then
		return one()
	end
	return ui.switch(function(): number
		return (generations:get()[module] or 0) % 2
	end, { [0] = one(), [1] = one() })
end

return M
