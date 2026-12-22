--!nonstrict
local SavedNames = (function() for _, f in { function() return require("../../overlay/engine/saved_names") end, function() return require("./saved_names") end, function() return require("./engine/saved_names") end, function() return require("../../engine/saved_names") end, function() return require("../../build/design-lab/engine/saved_names") end } do local ok, m = pcall(f) if ok then return m end end error("saved_names not found") end)()
-- design_import_file (audit 006 probe): the result says where the design
-- lives, read when the result is returned: "local" (a copy in the Lab) or
-- "linked" (lane 03 saves it back to the file the desktop window opened),
-- with no path or anything else that reads as access to a file. Text imports
-- are copies; a picker import becomes linked once lane 03 records the link.
local Designs = require("./engine/designs")
local J = require("./engine/json")
local install = require("./engine/import_design_file")

local passed, failed = 0, 0
local function check(ok: any, what: string)
	if ok then
		passed += 1
	else
		failed += 1
		print("FAIL " .. what)
	end
end

local tools, serves, emitted = {}, {}, {}
local on_sleep: (() -> ())? = nil
local z = {
	tool = function(t)
		tools[t.name] = t.run
	end,
	-- the tool waits for the desktop window; the window acts while it sleeps
	sleep = function()
		return { await = function()
			local f = on_sleep
			on_sleep = nil
			if f then
				f()
			end
		end }
	end,
}
local function serve(name, f)
	serves[name] = f
end
local function emit(name, payload)
	table.insert(emitted, { name = name, payload = payload })
end
local function import(args)
	local d = Designs.create(args.name or "Imported", J.decode(args.text))
	return { did = d.did, name = d.name, version = d.version, warnings = {}, images = {} }
end
install(z, serve, emit, import)
local run = tools.design_import_file
check(type(run) == "function", "the tool is registered")

local DESIGN_FILE = J.encode({ version = "2.6", children = { { type = "frame", id = "f", width = 10, height = 10 } } })
local function no_path(r: any): boolean
	local text = J.encode(r)
	return r.path == nil and r.file == nil and not string.find(text, "/home/", 1, true) and not string.find(text, "\"path\"", 1, true)
end

-- a text import is a copy
local r = run({ text = DESIGN_FILE, name = "From text" }, { chat = "c1" })
check(r.status == "imported" and r.source == "text", "a text import says so")
check(r.linked == false and r.storage == "local", "and is a local copy, not linked")
check(no_path(r), "with no path in the result")

-- a picker import: local until lane 03 links the file, then linked
local okF, FileLink = pcall(function() return require("./engine/file_link") end)
if okF and type(FileLink) == "table" then
	FileLink.deps = { Designs = Designs } -- its link records only need the design store here
end
local ticket, claimed, picked = nil, nil, nil
on_sleep = function()
	for _, e in emitted do
		if e.name == "design_file_picker" then
			ticket = e.payload.ticket
		end
	end
	claimed = serves.design_file_picker({ ticket = ticket, action = "claim" })
	picked = serves.design_file_picker({ ticket = ticket, action = "import", text = DESIGN_FILE })
end
local first = run({}, { chat = "c2" })
check(type(ticket) == "string" and claimed and claimed.accepted == true, "the window claims the picker it was asked to open")
local pending = { ticket = ticket }
check(first.status == "imported" and first.source == "picker", "the polled result names the picker as its source")
check(first.linked == false and first.storage == "local", "before the window links the file, it is local")
check(no_path(first), "with no path in the result")
if okF and type(FileLink) == "table" and type(FileLink.link) == "function" then
	-- what lane 03's file_link service records after the window opened the file
	Designs.kv_set("file:link:" .. first.did, { path = ("/home/someone/Designs/Board" .. SavedNames.EXT), name = ("Board" .. SavedNames.EXT), synced = 0 })
	check(FileLink.link(first.did) ~= nil, "lane 03 has a link for the design")
	local again = run({ ticket = pending.ticket }, { chat = "c2" })
	check(again.did == first.did and again.linked == true and again.storage == "linked", "polled after the link, it is linked")
	check(no_path(again), "still with no path, nothing that reads as access to the file")
	Designs.kv_set("file:link:" .. first.did, false)
	check(run({ ticket = pending.ticket }, { chat = "c2" }).storage == "local", "unlinked again, it says local")
else
	print("  import tool: link states skipped (no lane 03 file_link)")
end
check(picked ~= nil, "the picker import was accepted")

print(`import tool: {passed} passed, {failed} failed`)
if failed > 0 then
	error("failures", 0)
end
