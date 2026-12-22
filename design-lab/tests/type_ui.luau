--!nonstrict
-- A fake zgx `ui` and plugin `zeron` for type_ui_test.luau. The driver
-- (p09_typography_test.py) points the scratch copy's tab/pointer.luau and
-- zeron.luau here, since modules the luau CLI requires see no globals.
-- Nodes keep their props (children in the array part); popovers, `show`
-- and components are expanded by `M.render`, which lists every node.

local M = { calls = {}, answers = {}, files = {}, opened = {} }

local function state(v)
	local s = { v = v }
	function s:get()
		return self.v
	end
	function s:peek()
		return self.v
	end
	function s:set(x)
		self.v = x
	end
	return s
end

local function done(v, fail)
	return {
		after = function(_self, ok, err)
			if fail then
				if err then
					err(fail)
				end
			elseif ok then
				ok(v)
			end
		end,
	}
end
M.done = done

local function node(kind)
	return function(props, ...)
		return { kind = kind, props = if type(props) == "table" then props else { props } }
	end
end
local fake = {
	use_state = state,
	state = function(key, v) -- zgx: a window-wide state under a key
		assert(type(key) == "string", "ui.state needs a key")
		return state(v)
	end,
	computed = function(f)
		return { get = f, peek = f }
	end,
	effect = function(f)
		f()
	end,
	on_cleanup = function(_f) end,
	after = function(_ms, f)
		f()
	end,
	now = function() -- milliseconds, as zgx
		return os.clock() * 1000
	end,
	ref = function()
		return state(nil)
	end,
	show = function(f, n)
		return { kind = "show", fn = f, node = n }
	end,
	switch = function(f, cases, default) -- zgx: the case named by `f()`, rebuilt when it changes
		return { kind = "switch", fn = f, cases = cases, default = default }
	end,
	component = function(f)
		return function(props)
			return { kind = "component", fn = f, props = props }
		end
	end,
	open_files = function(o)
		table.insert(M.opened, o)
		return done(M.files)
	end,
	read_file = function(f, _o)
		if f.unreadable then
			error("not picked")
		end
		return done(f.data or "AAEAAA==")
	end,
	modifiers = { shift = state(false), control = state(false), alt = state(false), meta = state(false) },
}
M.ui = setmetatable(fake, {
	__index = function(_t, k)
		return node(k)
	end,
})

local service = {}
function service:call(name, args, _opts)
	table.insert(M.calls, { name = name, args = args })
	local a = M.answers[name]
	if type(a) == "function" then
		local ok, r = pcall(a, args)
		return if ok then done(r) else done(nil, r)
	end
	return done(a)
end
M.zeron = {
	service = function()
		return service
	end,
}

-- Every node under `n`, popovers built, components and `show` expanded:
-- { { kind, props } }.
function M.render(n, out)
	out = out or {}
	if type(n) ~= "table" then
		return out
	end
	if n.kind == "component" then
		return M.render(n.fn(n.props), out)
	elseif n.kind == "show" then
		if n.fn() then
			M.render(n.node, out)
		end
		return out
	elseif n.kind == "switch" then
		local c = n.cases[n.fn()] or n.default
		if type(c) == "function" then
			c = c({})
		end
		return M.render(c, out)
	end
	if not n.kind then
		for _, c in n do
			M.render(c, out)
		end
		return out
	end
	table.insert(out, n)
	local p = n.props or {}
	for _, c in ipairs(p) do
		M.render(c, out)
	end
	if n.kind == "popover" then
		M.render(p.anchor, out)
		if type(p.build) == "function" then
			M.render(p.build(), out)
		end
	end
	for _, k in { "trailing", "leading", "tooltip" } do
		if type(p[k]) == "table" then
			M.render(p[k], out)
		end
	end
	return out
end

function M.find(list, id)
	for _, n in list do
		if n.props and n.props.id == id then
			return n
		end
	end
	return nil
end

function M.texts(list)
	local out = {}
	for _, n in list do
		if n.kind == "text" and type(n.props[1]) == "string" then
			table.insert(out, n.props[1])
		end
	end
	return table.concat(out, "\n")
end

return M
