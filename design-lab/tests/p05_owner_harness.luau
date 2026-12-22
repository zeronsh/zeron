-- Lane 05, row 027: which Duplicate owns the selection, with the real
-- tab/service_source.luau making the Design's source (a fake host service).
-- p05_selection_test.py puts this in tab/ of a private loader-built copy.
--
-- The selection is one keyed state per Design (`design.<did>.selection`):
-- each source (a tab) made for the Design gets its own handle to it, and a
-- read is a fresh table each time (zgx-script value.rs `read`). The fake
-- `ui.state` here does the same, so nothing can lean on table identity.
-- service_source wraps the handle (p05_select `tracked`): every write
-- through any source of the Design counts, so a late answer of a Duplicate
-- selects (refused: restores) only while its own empty selection is still
-- the last write: not after a pick, a clear, an agent's selection, or a
-- newer Duplicate in either source.

local Fake = require("../pan_ui")
local ui = Fake.ui

-- keyed states as the runtime keeps them: one per key, a copy per read
local store = {}
local function deep_copy(t)
	if type(t) ~= "table" then
		return t
	end
	local o = {}
	for k, v in t do
		o[k] = deep_copy(v)
	end
	return o
end
ui.state = function(key, initial)
	if store[key] == nil then
		store[key] = { v = deep_copy(initial) }
	end
	local cell = store[key]
	local h = {}
	function h:get()
		return deep_copy(cell.v)
	end
	function h:peek()
		return deep_copy(cell.v)
	end
	function h:set(v)
		cell.v = deep_copy(v)
	end
	function h:update(f)
		local c = deep_copy(cell.v)
		local r = f(c)
		cell.v = deep_copy(if r == nil then c else r)
	end
	return h
end
local timers = {}
ui.after = function(_ms, f)
	table.insert(timers, f)
end
ui.now = function()
	return 0
end
ui.batch = function(f)
	return f()
end

-- the host service: calls wait until answered; events are delivered by hand
local calls, handlers = {}, {}
local service = {}
function service:call(name, args)
	local c = { name = name, args = args }
	table.insert(calls, c)
	return {
		after = function(_p, ok, failed)
			c.ok, c.failed = ok, failed
			-- (with lane 29 applied, writes wait for this window's session:
			-- the host hands one out at once)
			if name == "ws_session" and ok then
				ok({ session = "win:p05-owner" })
			end
		end,
	}
end
function service:on(name, f)
	handlers[name] = handlers[name] or {}
	table.insert(handlers[name], f)
	return function() end
end
local zeron = {
	service = function()
		return service
	end,
}

local failures, checks = 0, 0
local function check(ok, what)
	checks += 1
	if not ok then
		failures += 1
		print("FAIL " .. what)
	end
end

local P05 = require("./p05_select")
local make = require("./service_source")
local a = make(zeron, "d1", {})
local b = make(zeron, "d1", {}) -- a second tab on the same Design
local other = make(zeron, "d2", {}) -- another Design

check(P05.tracked ~= nil, "p05_select has `tracked`")
check(a.selection ~= b.selection, "each source has its own handle")

local function str(src): string
	local s = src.selection:peek() or {}
	table.sort(s)
	return table.concat(s, ",")
end
local function edits()
	local out = {}
	for _, c in calls do
		if c.name == "edit" then
			table.insert(out, c)
		end
	end
	return out
end
local function last_edit()
	local e = edits()
	return e[#e]
end
local function selects(): { string }
	local out = {}
	for _, c in calls do
		if c.name == "select" then
			table.insert(out, table.concat(c.args.ids, ","))
		end
	end
	return out
end
-- a Duplicate as the shell's palette row sends it (tab/shell.luau)
local open = { true, true }
local function duplicate(src, n)
	return P05.duplicate({
		ops = { { op = "duplicate", ids = src.selection:peek() } },
		label = "Duplicate",
		send = src.edit,
		get = function()
			return src.selection:peek()
		end,
		state = src.selection,
		set = function(ids)
			src.selection:set(ids)
			src.select(ids)
		end,
		alive = function()
			return open[n]
		end,
	})
end
local function answer(e, ids)
	e.ok({ version = 2, ids = ids })
end
local function refuse(e)
	e.failed("refused")
end

-- one Duplicate: its copies selected, and the host told
a.selection:set({ "x" })
check(duplicate(a, 1), "a Duplicate goes out")
local e1 = last_edit()
check(e1 and e1.args.did == "d1" and e1.args.ops[1].op == "duplicate", "one duplicate edit to the host")
check(str(a) == "" and str(b) == "", "while it waits nothing is selected, in either tab")
answer(e1, { "x_c1" })
check(str(a) == "x_c1" and str(b) == "x_c1", `its answer selects the copy ({str(a)})`)
local sel_calls = selects()
check(sel_calls[#sel_calls] == "x_c1", "and tells the host")

-- a pick, then a clear, through the source: the answer leaves it empty
a.selection:set({ "x" })
duplicate(a, 1)
local e2 = last_edit()
a.selection:set({ "y" })
a.selection:set({})
answer(e2, { "x_c2" })
check(str(a) == "", `picked then cleared: the late answer selects nothing ({str(a)})`)
-- the same, refused: nothing restored
a.selection:set({ "x" })
duplicate(a, 1)
local e3 = last_edit()
a.selection:set({ "y" })
a.selection:set({})
refuse(e3)
check(str(a) == "", `picked then cleared: a late refusal restores nothing ({str(a)})`)

-- the other tab on the same Design picks and clears: same
a.selection:set({ "x" })
duplicate(a, 1)
local e4 = last_edit()
b.selection:set({ "y" })
b.selection:set({})
answer(e4, { "x_c4" })
check(str(a) == "", `the other tab's pick and clear: nothing selected ({str(a)})`)

-- an agent's selection while waiting (the host's `selection` event)
a.selection:set({ "x" })
duplicate(a, 1)
local e5 = last_edit()
for _, f in handlers.selection or {} do
	f({ did = "d1", by = "agent", ids = {} })
end
answer(e5, { "x_c5" })
check(str(a) == "", `an agent's selection while waiting is kept ({str(a)})`)

-- another Design's writes don't count against this one
a.selection:set({ "x" })
duplicate(a, 1)
local e6 = last_edit()
other.selection:set({ "z" })
other.selection:set({})
answer(e6, { "x_c6" })
check(str(a) == "x_c6", `another Design's selection doesn't count ({str(a)})`)

-- A waiting, B picked and duplicated in the other tab: either order, and A refused
local function ab(order, a_refused)
	a.selection:set({ "x" })
	duplicate(a, 1)
	local ea = last_edit()
	b.selection:set({ "y" })
	duplicate(b, 2)
	local eb = last_edit()
	local function fa()
		if a_refused then
			refuse(ea)
		else
			answer(ea, { "x_a" })
		end
	end
	local function fb()
		answer(eb, { "y_b" })
	end
	if order == "ab" then
		fa()
		fb()
	else
		fb()
		fa()
	end
	return str(a)
end
check(ab("ab", false) == "y_b", "A then B: B's copy selected")
check(ab("ba", false) == "y_b", "B then A: B's copy stays selected")
check(ab("ab", true) == "y_b", "A refused, then B: B's copy selected, x not restored")
check(ab("ba", true) == "y_b", "B, then A refused: B's copy stays")

-- B refused after A answered: B's own selection back
a.selection:set({ "x" })
duplicate(a, 1)
local ea = last_edit()
b.selection:set({ "y" })
duplicate(b, 2)
local eb = last_edit()
answer(ea, { "x_a" })
refuse(eb)
check(str(a) == "y", `B refused after A: y selected again ({str(a)})`)

-- the tab closed: its answer changes nothing for the other tab
a.selection:set({ "x" })
duplicate(a, 1)
local e7 = last_edit()
open[1] = false
local n_sel = #selects()
answer(e7, { "x_c7" })
check(str(b) == "" and #selects() == n_sel, `tab 1 closed: its answer selects nothing in tab 2 ({str(b)})`)
open[1] = true
-- and the other tab's own Duplicate after that works
b.selection:set({ "y" })
duplicate(b, 2)
answer(last_edit(), { "y_c8" })
check(str(b) == "y_c8", `then tab 2's own Duplicate selects its copy ({str(b)})`)

-- a selection not made by service_source (untracked): a newer Duplicate
-- still takes the ownership, so the older answer leaves it alone
local plain = ui.state("plain.selection", {})
local plain_sent = {}
local function plain_dup(ids)
	plain:set(ids)
	return P05.duplicate({
		ops = { { op = "duplicate", ids = ids } },
		label = "Duplicate",
		send = function(_ops, _label, opts)
			table.insert(plain_sent, opts.done)
		end,
		get = function()
			return plain:peek()
		end,
		state = plain,
		set = function(v)
			plain:set(v)
		end,
	})
end
plain_dup({ "x" })
plain_dup({ "y" })
plain_sent[1](true, { ids = { "x_p" } })
check(#plain:peek() == 0, `untracked: the older answer doesn't take the newer Duplicate's selection ({table.concat(plain:peek(), ",")})`)
plain_sent[2](true, { ids = { "y_p" } })
check(table.concat(plain:peek(), ",") == "y_p", "untracked: the newer answer selects its copy")

print(`p05_owner_harness: {checks - failures}/{checks} checks, {failures} failed`)
if failures > 0 then
	error("failures", 0)
end
