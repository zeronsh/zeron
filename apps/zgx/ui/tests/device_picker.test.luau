local Devices = require("@ds/devices")

local function settle(app: any)
	app:frames(30)
end

local function labels(rows: { any }): { string }
	local out = {}
	for _, d in rows do
		table.insert(out, d.label)
	end
	return out
end

local function top(app: any, sel: string): number
	local first = string.match(app:tree(sel), "[^\n]+") or ""
	return tonumber(string.match(first, " %-?%d+,(%-?%d+) %d+x%d+")) or -1
end

local DAY = 86400
local NOW = 1_800_000_000

-- As the person's machine listed them: offline ones mixed in among the online.
local MIXED = {
	{ value = "here", label = "honeypot-1", you = true, platform = "linux" },
	{ value = "uid", label = "Uid-5112-25U", offline = true, seen = NOW - 1 * DAY, platform = "linux", description = "Offline · last seen 1 d ago" },
	{ value = "m2a", label = "M2A", platform = "macos" },
	{ value = "fwin", label = "F-win", offline = true, seen = NOW - 4 * DAY, platform = "windows", description = "Offline · last seen 4 d ago" },
	{ value = "pot", label = "honeypot", offline = true, seen = NOW - 36 * DAY, platform = "linux", description = "Offline · last seen 36 d ago" },
	{ value = "studio", label = "Studio", platform = "macos" },
	{ value = "old", label = "Old box", offline = true, platform = "linux", description = "Offline" },
	{ value = "box", label = "Build box", offline = true, seen = NOW - 2 * 3600, platform = "linux", description = "Offline · last seen 2 h ago" },
}

test("device picker: this device first, then online ones, then offline ones by when they were last seen", function()
	expect(table.concat(labels(Devices.order(MIXED)), ", ")).to_be(
		"honeypot-1, M2A, Studio, Build box, Uid-5112-25U, F-win, honeypot, Old box"
	)
end)

test("device picker: within a group the given order holds, and this device leads wherever it was listed", function()
	local rows = {
		{ label = "b", offline = true, seen = 5 },
		{ label = "c" },
		{ label = "a", offline = true, seen = 5 },
		{ label = "d" },
		{ label = "you", you = true },
	}
	expect(table.concat(labels(Devices.order(rows)), ", ")).to_be("you, c, d, b, a")
end)

test("device picker: each row shows its OS's logo, Cloud its cloud, a phone a phone, anything else the computer", function()
	expect(Devices.icon { platform = "linux" }).to_be("os-linux")
	expect(Devices.icon { platform = "macos" }).to_be("os-apple")
	expect(Devices.icon { platform = "windows" }).to_be("os-windows")
	expect(Devices.icon { platform = "ios" }).to_be("smartphone")
	expect(Devices.icon { platform = "android" }).to_be("smartphone")
	expect(Devices.icon { platform = "freebsd" }).to_be("monitor")
	expect(Devices.icon {}).to_be("monitor")
	expect(Devices.icon { cloud = true }).to_be("cloud")
	expect(Devices.icon { platform = "cloud" }).to_be("cloud")
	expect(Devices.icon { cloud = true, platform = "linux" }).to_be("cloud")
end)

test("device picker: the OS glyphs ship in the icon set", function()
	local svgs = require("@ds/icon_svgs")
	for _, name in { "os-apple", "os-windows", "os-linux", "monitor", "smartphone", "cloud" } do
		expect(type(svgs[name])).to_be("string")
	end
end)

local function opened(): any
	local app = mount("composer_place_fixture.luau")
	app:resize(900, 900)
	settle(app)
	app:set_state("test_place_devices", MIXED)
	app:set_state("test_place_device", "here")
	settle(app)
	app:click('role:button "Branch"')
	settle(app)
	app:hover('role:menuitem "Device"')
	settle(app)
	return app
end

local function in_order(app: any, names: { string })
	local last = -math.huge
	for _, name in names do
		local y = top(app, `.dropdown-panel[2] >> "{name}"`)
		expect(y > last).to_be(true)
		last = y
	end
end

test("device picker: the composer's Device list reads You, online, then offline by last seen", function()
	local app = opened()
	expect(app:has('"Search devices…"')).to_be(true)
	-- The panel shows seven rows and scrolls for the rest.
	in_order(app, { "honeypot-1", "M2A", "Studio", "Build box", "Uid-5112-25U", "F-win", "honeypot" })
	expect(app:error()).to_be(nil)
end)

test("device picker: searching keeps the same grouping", function()
	local app = opened()
	app:type('role:textbox "Search devices…"', "o")
	settle(app)
	expect(app:has('.dropdown-panel[2] >> "M2A"')).to_be(false)
	in_order(app, { "honeypot-1", "Studio", "Build box", "honeypot", "Old box" })
	expect(app:error()).to_be(nil)
end)
