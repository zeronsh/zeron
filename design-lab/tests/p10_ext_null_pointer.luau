--!nonstrict
-- A stand-in for tab/pointer.luau in p10_ext_null_test.luau: a `ui` whose
-- state refuses what zgx's state refuses (userdata, functions) and frozen
-- tables (a service reply kept as it came), components rendered at once with
-- their hooks, and a Kit that builds plain nodes.
local S = { NULL = newproxy(false), refused = {} }

local function bad(v, path, seen): string?
	local t = type(v)
	if t == "userdata" then
		return path .. " is userdata"
	elseif t == "function" or t == "thread" then
		return path .. " is a " .. t
	elseif t == "table" then
		if table.isfrozen(v) then
			return path .. " is a frozen table (a reply kept as it came)"
		end
		if seen[v] then
			return nil
		end
		seen[v] = true
		for k, x in v do
			local why = bad(x, path .. "." .. tostring(k), seen)
			if why then
				return why
			end
		end
	end
	return nil
end

local current = nil -- the component rendering: { hooks, at }
local comps = {}

local function state(init)
	local box = { v = init }
	local o = {}
	function o:get()
		return box.v
	end
	function o:set(v)
		local why = bad(v, "state", {})
		if why then
			table.insert(S.refused, why)
			error("ui.state refused: " .. why)
		end
		box.v = v
	end
	return o
end

local ui = {}
function ui.use_state(init)
	if not current then
		return state(init)
	end
	current.at += 1
	local h = current.hooks[current.at]
	if not h then
		h = state(init)
		current.hooks[current.at] = h
	end
	return h
end
function ui.effect(f)
	f()
end
function ui.presence(get, render)
	return render(get())
end
function ui.component(fn)
	return function(props)
		return { comp = fn, props = props, hooks = {} }
	end
end
function ui.toggle(st)
	return function()
		st:set(not st:get())
	end
end
local function node(kind)
	return function(t)
		t = t or {}
		t.kind = kind
		return t
	end
end
ui.div, ui.row, ui.column, ui.text, ui.button, ui.menu = node("div"), node("row"), node("column"), node("text"), node("button"), node("menu")
S.ui = ui

S.Kit = {
	icon = function()
		return { kind = "icon" }
	end,
	menu_item = function(_, o)
		return { kind = "item", label = o.label, on_click = o.on_click }
	end,
	pop_style = function()
		return {}
	end,
	section = function(_, title, _x, body)
		return { kind = "section", title = title, children = body }
	end,
	check = function(_, o)
		return { kind = "check", o = o }
	end,
}

-- Renders a component node (and what it returns) until only plain nodes are left.
local function render(c)
	local was = current
	current = { hooks = c.hooks, at = 0 }
	local ok, out = pcall(c.comp, c.props)
	current = was
	if not ok then
		error(out, 0)
	end
	c.out = out
	return out
end

local function walk(t, f, seen)
	if type(t) ~= "table" or seen[t] then
		return
	end
	seen[t] = true
	if t.comp then
		if not t.out then
			table.insert(comps, t)
			render(t)
		end
		walk(t.out, f, seen)
		return
	end
	f(t)
	for _, v in t do
		walk(v, f, seen)
	end
end

function S.build(tree)
	if type(tree) == "function" then
		tree = tree({})
	end
	walk(tree, function() end, {})
	return tree
end

-- Every component built so far renders again (a document change).
function S.rerender()
	for _, c in comps do
		render(c)
	end
end

-- Clicks the item `label` in the `nth` menu of a fresh inspector tree.
function S.click(tree, label, nth)
	tree = S.build(tree)
	local menus = {}
	walk(tree, function(t)
		if t.kind == "menu" then
			table.insert(menus, t)
		end
	end, {})
	local m = assert(menus[nth], "menu " .. nth)
	for _, it in m do
		if type(it) == "table" and it.kind == "item" and it.label == label then
			it.on_click()
			return
		end
	end
	error("no item " .. label)
end

return S
