local M = {}

local has_ui = type(ui) == "table" or type(ui) == "userdata"
local ready = has_ui and pcall(function()
	return ui.t("language.system")
end)
if has_ui and not ready then
	ready = pcall(function()
		ui.i18n { dir = "locales", source = "en" }
	end)
end

local function catalog(): boolean
	if not ready and has_ui then
		ready = pcall(function()
			return ui.t("language.system")
		end)
	end
	return ready
end

local english: { [string]: string }? = nil
local function value(v: any): any
	if type(v) == "function" then
		return v()
	elseif type(v) == "table" or type(v) == "userdata" then
		local ok, got = pcall(function()
			return v:get()
		end)
		return if ok then got else tostring(v)
	end
	return v
end
local function format(msg: string, args: { [string]: any }, count: number?): string
	local out = {}
	local i, n = 1, #msg
	local function word(): string
		local w = string.match(msg, "^%s*([%w_.=-]+)%s*", i)
		if w then
			local _, e = string.find(msg, "^%s*[%w_.=-]+%s*", i)
			i = (e :: number) + 1
		end
		return w or ""
	end
	local function branch(): string
		local depth, from = 1, i
		while i <= n do
			local c = string.sub(msg, i, i)
			if c == "{" then
				depth += 1
			elseif c == "}" then
				depth -= 1
				if depth == 0 then
					local body = string.sub(msg, from, i - 1)
					i += 1
					return body
				end
			end
			i += 1
		end
		return string.sub(msg, from)
	end
	while i <= n do
		local c = string.sub(msg, i, i)
		if c == "'" and string.sub(msg, i + 1, i + 1) == "'" then
			table.insert(out, "'")
			i += 2
		elseif c == "'" and string.find(string.sub(msg, i + 1, i + 1), "[{}#|]") then
			local close = string.find(msg, "'", i + 1, true) or (n + 1)
			table.insert(out, string.sub(msg, i + 1, close - 1))
			i = close + 1
		elseif c == "#" and count ~= nil then
			table.insert(out, tostring(count))
			i += 1
		elseif c == "{" then
			i += 1
			local name = word()
			local v = value(args[name])
			if string.sub(msg, i, i) == "}" then
				i += 1
				table.insert(out, if v == nil then `\{{name}\}` else tostring(v))
			else
				i += 1
				local kind = word()
				if kind == "plural" or kind == "select" or kind == "selectordinal" then
					i += 1
					local chosen: string? = nil
					local other: string? = nil
					while true do
						local key = word()
						if key == "" then
							break
						end
						i += 1
						local body = branch()
						if key == "other" then
							other = body
						end
						if chosen == nil then
							if kind == "select" then
								if key == tostring(v) then
									chosen = body
								end
							elseif key == `={tostring(v)}` or (key == "one" and tonumber(v) == 1) then
								chosen = body
							end
						end
					end
					local _, e = string.find(msg, "^%s*}", i)
					i = (e or i) + 1
					local num = if kind ~= "select" then tonumber(v) else nil
					table.insert(out, format(chosen or other or "", args, num))
				else
					local close = string.find(msg, "}", i, true) or n
					i = close + 1
					table.insert(out, tostring(v))
				end
			end
		else
			table.insert(out, c)
			i += 1
		end
	end
	return table.concat(out)
end
local function english_of(key: string, args: { [string]: any }?): string
	if not english then
		local ok, words = pcall(require, "@self/locale_en")
		english = if ok then words else {}
	end
	local msg = (english :: { [string]: string })[key]
	if msg == nil then
		return key
	end
	return format(msg, args or {}, nil)
end

function M.format(msg: string, args: { [string]: any }?): string
	return format(msg, args or {}, nil)
end

local platform: string? = nil
function M.platform(): string
	if platform == nil then
		if not has_ui then
			platform = ""
		else
			local ok, name = pcall(function(): any
				return ui.shared("platform", ""):peek()
			end)
			platform = if ok and type(name) == "string" then name else ""
		end
	end
	return platform :: string
end

function M.t(key: string, args: { [string]: any }?): Message | string
	if catalog() then
		return ui.t(key, args)
	end
	return english_of(key, args)
end

function M.s(key: string, args: { [string]: any }?): string
	if catalog() then
		return ui.t(key, args):get()
	end
	return english_of(key, args)
end

function M.elapsed(seconds: number): string
	local t = math.max(0, math.floor(seconds))
	if t < 60 then
		return M.s("time.short.seconds", { n = t })
	end
	local m = t // 60
	if m < 60 then
		return M.s("time.short.minutes_seconds", { m = m, s = t % 60 })
	end
	return M.s("time.short.hours_minutes_seconds", { h = m // 60, m = m % 60, s = t % 60 })
end

function M.ago_short(seconds: number): string
	local t = math.max(0, math.floor(seconds))
	if t < 60 then
		return M.s("time.now")
	elseif t < 3600 then
		return M.s("time.short.minutes", { n = t // 60 })
	elseif t < 86400 then
		return M.s("time.short.hours", { n = t // 3600 })
	elseif t < 7 * 86400 then
		return M.s("time.short.days", { n = t // 86400 })
	end
	return M.s("time.short.weeks", { n = t // (7 * 86400) })
end

function M.ago(seconds: number): string
	local t = math.max(0, math.floor(seconds))
	if t < 45 then
		return M.s("time.just_now")
	elseif t < 3600 then
		return M.s("time.ago.minutes", { n = math.max(1, t // 60) })
	elseif t < 86400 then
		return M.s("time.ago.hours", { n = t // 3600 })
	elseif t < 7 * 86400 then
		local d = t // 86400
		return if d == 1 then M.s("time.yesterday") else M.s("time.ago.days", { n = d })
	elseif t < 30 * 86400 then
		return M.s("time.ago.weeks", { n = t // (7 * 86400) })
	elseif t < 365 * 86400 then
		return M.s("time.ago.months", { n = t // (30 * 86400) })
	end
	return M.s("time.ago.years", { n = t // (365 * 86400) })
end

local function parts(at: number): { [string]: string }
	local d = os.date("*t", math.floor(at)) :: any
	return { m = tostring(d.month), day = tostring(d.day), year = tostring(d.year), wd = tostring(d.wday) }
end

function M.date(at: number): string
	return M.s("time.date", parts(at))
end

function M.month_day(at: number): string
	return M.s("time.month_day", parts(at))
end

function M.weekday(at: number): string
	return M.s("time.weekday_short", { d = parts(at).wd })
end

function M.clock(at: number): string
	local d = os.date("*t", math.floor(at)) :: any
	local h = d.hour % 12
	return M.s("time.clock_12", {
		h = tostring(if h == 0 then 12 else h),
		mm = string.format("%02d", d.min),
		half = if d.hour < 12 then "am" else "pm",
	})
end

function M.when(at: number, now: number?): string
	local function day(t: number): number
		local d = os.date("*t", math.floor(t)) :: any
		d.hour, d.min, d.sec = 12, 0, 0
		return os.time(d) // 86400
	end
	local apart = math.abs(day(at) - day(now or os.time()))
	if apart == 0 then
		return M.clock(at)
	elseif apart < 7 then
		return M.s("time.day_clock", { day = M.weekday(at), time = M.clock(at) })
	end
	return M.s("time.day_clock", { day = M.month_day(at), time = M.clock(at) })
end

function M.exact(at: number): string
	local d = os.date("*t", math.floor(at)) :: any
	return M.s("time.date_time", { date = M.date(at), time = string.format("%02d:%02d", d.hour, d.min) })
end

return M
