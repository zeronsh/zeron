-- How a list of devices to pick from is laid out: this device first, then the
-- ones online, then the ones offline (the most recently seen first), each row
-- marked with its OS. Shared by every device picker so they all read alike.

local Icon = require("./icon")

local M = {}

export type Row = {
	you: boolean?,
	offline: boolean?,
	cloud: boolean?,
	platform: string?,
	seen: number?,
}

local function group(d: Row): number
	if d.you then
		return 1
	end
	return if d.offline then 3 else 2
end

-- The rows in picker order, keeping the given order within a group (and, for
-- offline rows, the given order among those seen at the same time).
function M.order<T>(rows: { T }): { T }
	local keyed = {}
	for i, d in rows do
		table.insert(keyed, { row = d, at = i })
	end
	table.sort(keyed, function(a, b): boolean
		local ra, rb = a.row :: any, b.row :: any
		local ga, gb = group(ra), group(rb)
		if ga ~= gb then
			return ga < gb
		end
		if ga == 3 then
			local sa, sb = ra.seen or -math.huge, rb.seen or -math.huge
			if sa ~= sb then
				return sa > sb
			end
		end
		return a.at < b.at
	end)
	local out = {}
	for _, k in keyed do
		table.insert(out, k.row)
	end
	return out
end

local BY_PLATFORM: { [string]: Icon.Name } = {
	macos = "os-apple",
	darwin = "os-apple",
	windows = "os-windows",
	linux = "os-linux",
	ios = "smartphone",
	ipados = "smartphone",
	android = "smartphone",
}

-- A device's glyph: Cloud's cloud, its OS's logo, a phone, or the plain
-- computer when the OS isn't one we know.
function M.icon(d: Row): Icon.Name
	local platform = string.lower(d.platform or "")
	if d.cloud or platform == "cloud" then
		return "cloud"
	end
	return BY_PLATFORM[platform] or "monitor"
end

return M
