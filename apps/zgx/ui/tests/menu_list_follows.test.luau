local BOX = 'role:textbox "Message"'

local function settle(app: any)
	app:frames(30)
end

local function chat(): any
	local app = mount("chat_fixture.luau")
	app:resize(1000, 900)
	app:command("go_s2")
	settle(app)
	return app
end

local function box(line: string): (number, number, number, number)
	local x, y, w, h = line:match(" (%-?[%d.]+),(%-?[%d.]+) ([%d.]+)x([%d.]+)")
	return tonumber(x) :: number, tonumber(y) :: number, tonumber(w) :: number, tonumber(h) :: number
end

local function shows(app: any, i: number, case: string)
	local tree = app:tree("#mention-tray")
	local top, bottom, y, b = nil, nil, nil, nil
	for line in tree:gmatch("[^\n]+") do
		if line:find(" listbox ", 1, true) then
			local _, ly, _, lh = box(line)
			top, bottom = ly, ly + lh
		elseif line:find(`#mention%-{i}%f[^%w%-]`) then
			local _, ly, _, lh = box(line)
			y, b = ly, ly + lh
		end
	end
	if not top or not bottom or not y or not b then
		error(`{case}: no list or no row {i} in:\n{tree}`)
	end
	local inside = (y :: number) >= (top :: number) - 0.5 and (b :: number) <= (bottom :: number) + 0.5
	expect(`{case}: row {i} at {y}..{b} in {top}..{bottom}: {inside}`).to_be(`{case}: row {i} at {y}..{b} in {top}..{bottom}: true`)
end

local function key(app: any, k: string)
	app:key(k)
	settle(app)
end

local function walk(app: any, what: string, rows: number): number
	local n = app:count("#mention-tray >> role:option")
	-- (More rows than show: the list scrolls.)
	expect(`{what}: {n} rows, more than {rows}: {n > rows}`).to_be(`{what}: {n} rows, more than {rows}: true`)
	shows(app, 1, `{what} opened`)
	for i = 2, n do
		key(app, "ArrowDown")
		shows(app, i, `{what} down`)
	end
	key(app, "ArrowDown")
	shows(app, 1, `{what} round to the first`)
	key(app, "ArrowUp")
	shows(app, n, `{what} round to the last`)
	for i = n - 1, 1, -1 do
		key(app, "ArrowUp")
		shows(app, i, `{what} up`)
	end
	return n
end

test("the / list scrolls with its lit row, down past what shows and round its ends; a new query starts at its top", function()
	local app = chat()
	app:type(BOX, "/")
	settle(app)
	local n = walk(app, "/", 7)
	for _ = 2, n do
		key(app, "ArrowDown")
	end
	shows(app, n, "/ at its end")
	app:type(BOX, "c")
	settle(app)
	key(app, "Backspace")
	shows(app, 1, "/ typed at")
end)

test("the @ launcher scrolls with its lit row through its sections; a scope switched to starts at its top", function()
	local app = chat()
	app:command("drop_pictures")
	settle(app)
	app:type(BOX, "@")
	settle(app)
	local n = walk(app, "@ all", 8)
	for _ = 2, n do
		key(app, "ArrowDown")
	end
	shows(app, n, "@ at its end")
	key(app, "Tab")
	shows(app, 1, "@ a scope")
end)
