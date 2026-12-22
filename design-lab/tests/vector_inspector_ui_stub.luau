--!nonstrict
-- Test stand-in for tab/pointer.luau (vector_inspector_test.luau): a ui
-- whose state refuses userdata, as zgx's does. Installed only in the
-- test's own scratch copy, never in the plugin.
-- zgx's state contract: nil, booleans, numbers, strings, lists, tables and
-- elements, never userdata (anywhere inside a table either).
local function plain(v, seen)
	local t = type(v)
	if t == "userdata" or t == "function" or t == "thread" or t == "buffer" then
		return false
	end
	if t == "table" then
		seen = seen or {}
		if seen[v] then
			return true
		end
		seen[v] = true
		for k, x in v do
			if not plain(k, seen) or not plain(x, seen) then
				return false
			end
		end
	end
	return true
end
local function new_state(init)
	local s = { v = init }
	function s:get()
		return self.v
	end
	function s:peek()
		return self.v
	end
	function s:set(v)
		if not plain(v) then
			error("state holds nil, booleans, numbers, strings, lists, tables and elements, not userdata")
		end
		self.v = v
	end
	return s
end
local named = {}
local function el(kind)
	return function(props)
		return { kind = kind, props = props }
	end
end
local fake = {
	use_state = new_state,
	state = function(name, init)
		named[name] = named[name] or new_state(init)
		return named[name]
	end,
	effect = function(fn)
		fn()
	end,
	component = function(render)
		return function(props)
			return render(props)
		end
	end,
	after = function(_, fn) end,
	now = function()
		return 0
	end,
	modifiers = function()
		return {}
	end,
	row = el("row"),
	column = el("column"),
	div = el("div"),
	button = el("button"),
	text = el("text"),
	path = function()
		return {}
	end,
}
fake.plain = plain
return { ui = fake }
