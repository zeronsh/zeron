-- The browser's settings and what it keeps, this Mac's, across launches: what Settings → Browser sets (screens/settings/browser) and the panel's browser tab reads

local M = {}

local auth: any = nil
do
	local ok, found = pcall(function(): any
		return (require :: any)("@account/auth")
	end)
	if ok then
		auth = found
	end
end

function M.profile(): string?
	local ok, account = pcall(function(): any
		return if auth and auth.account then auth.account:get() else nil
	end)
	if ok and type(account) == "table" then
		if account.state == "restoring" then
			return nil
		end
		local user = account.user
		if type(user) == "table" and type(user.id) == "string" and user.id ~= "" then
			return `zeron-{user.id}`
		end
	end
	return "zeron-local"
end

export type Visit = { url: string, title: string?, at: number, count: number?, icon: string? }

M.ENGINES = {
	{ id = "google", name = "Google", url = "https://www.google.com/search?q=%s" },
	{ id = "duckduckgo", name = "DuckDuckGo", url = "https://duckduckgo.com/?q=%s" },
	{ id = "bing", name = "Bing", url = "https://www.bing.com/search?q=%s" },
	{ id = "brave", name = "Brave Search", url = "https://search.brave.com/search?q=%s" },
	{ id = "kagi", name = "Kagi", url = "https://kagi.com/search?q=%s" },
	{ id = "ecosia", name = "Ecosia", url = "https://www.ecosia.org/search?q=%s" },
}

M.engine = ui.persist("browser_search_engine", "google")
M.default_zoom = ui.persist("browser_default_zoom", 1)
M.inspectable = ui.persist("browser_inspectable", true)
M.keep_history = ui.persist("browser_keep_history", true)
local zooms = ui.persist("browser_site_zoom", {} :: { [string]: number })
M.site_zooms = zooms
local visits = ui.persist("browser_history", {} :: { [string]: { Visit } })

M.MOST_VISITS = 500

M.custom_engine = ui.persist("browser_custom_search", "")

function M.valid_template(t: string): boolean
	local scheme, rest = string.match(t, "^(https?)://(.+)$")
	if not scheme or not rest then
		return false
	end
	local host = string.match(rest, "^([^/?#]+)")
	if not host or string.find(host, "%", 1, true) or string.find(host, "@", 1, true) then
		return false
	end
	return string.find(rest, "%s", 1, true) ~= nil
end

function M.engine_url(): string
	local id = M.engine:get()
	if id == "custom" then
		local t = M.custom_engine:get()
		return if M.valid_template(t) then t else M.ENGINES[1].url
	end
	for _, e in M.ENGINES do
		if e.id == id then
			return e.url
		end
	end
	return M.ENGINES[1].url
end

function M.engine_options(): { { value: string, label: string } }
	local out = {}
	for _, e in M.ENGINES do
		table.insert(out, { value = e.id, label = e.name })
	end
	table.insert(out, { value = "custom", label = ui.t("settings.browser.search_engine.custom"):get() })
	return out
end

M.ZOOMS = { 0.5, 0.67, 0.75, 0.8, 0.9, 1, 1.1, 1.25, 1.5, 1.75, 2, 2.5, 3 }

function M.step_zoom(z: number, by: number): number
	if by > 0 then
		for _, level in M.ZOOMS do
			if level > z + 0.001 then
				return level
			end
		end
		return M.ZOOMS[#M.ZOOMS]
	end
	for i = #M.ZOOMS, 1, -1 do
		if M.ZOOMS[i] < z - 0.001 then
			return M.ZOOMS[i]
		end
	end
	return M.ZOOMS[1]
end

function M.percent(z: number): string
	return `{math.floor(z * 100 + 0.5)}%`
end

function M.zoom_options(): { { value: number, label: string } }
	local out = {}
	for _, z in M.ZOOMS do
		table.insert(out, { value = z, label = M.percent(z) })
	end
	return out
end

function M.zoom_of(host: string?): number
	local z = if host then zooms:get()[host] else nil
	return z or M.default_zoom:get()
end

function M.set_zoom(host: string?, z: number)
	if not host then
		return
	end
	local keep = if math.abs(z - M.default_zoom:peek()) < 0.001 then nil else z
	if zooms:peek()[host] ~= keep then
		zooms:set_key(host, keep)
	end
end

function M.reset_zooms()
	zooms:set({})
end

function M.zoomed_sites(): number
	local n = 0
	for _ in zooms:get() do
		n += 1
	end
	return n
end

local function kept(profile: string): { Visit }
	return visits:peek()[profile] or {}
end

local function keep(profile: string, list: { Visit }?)
	visits:set_key(profile, if list and #list > 0 then list else nil)
end

local function keepable(url: string?): boolean
	return type(url) == "string" and (string.sub(url, 1, 7) == "http://" or string.sub(url, 1, 8) == "https://")
end

function M.visit(profile: string, url: string, title: string?)
	if not M.keep_history:peek() or not keepable(url) then
		return
	end
	local now = os.time()
	local list = kept(profile)
	local head = list[1]
	if head and head.url == url then
		local same = table.clone(head)
		same.at = now
		if title and title ~= "" then
			same.title = title
		end
		local next = table.clone(list)
		next[1] = same
		keep(profile, next)
		return
	end
	local next: { Visit } = { { url = url, title = if title and title ~= "" then title else nil, at = now, count = 1 } }
	for _, v in list do
		if v.url == url then
			next[1].count = (v.count or 1) + 1
			next[1].icon = v.icon
			if not next[1].title then
				next[1].title = v.title
			end
		elseif #next < M.MOST_VISITS then
			table.insert(next, v)
		end
	end
	keep(profile, next)
end

function M.retitle(profile: string, url: string, title: string)
	if title == "" then
		return
	end
	local list = kept(profile)
	for i, v in list do
		if v.url == url then
			if v.title ~= title then
				local next = table.clone(list)
				local one = table.clone(v)
				one.title = title
				next[i] = one
				keep(profile, next)
			end
			return
		end
	end
end

function M.set_icon(profile: string, url: string, icon: string?)
	local list = kept(profile)
	for i, v in list do
		if v.url == url then
			if v.icon ~= icon then
				local next = table.clone(list)
				local one = table.clone(v)
				one.icon = icon
				next[i] = one
				keep(profile, next)
			end
			return
		end
	end
end

local function host_of(url: string): string?
	return string.match(url, "^%a[%w+.-]*://([^/?#:]+)")
end

function M.icon_of(profile: string, host: string): string?
	for _, v in M.history(profile) do
		if v.icon and host_of(v.url) == host then
			return v.icon
		end
	end
	return nil
end

function M.site_name(host: string): string
	local labels = {}
	for part in string.gmatch(string.lower(host), "[^.]+") do
		table.insert(labels, part)
	end
	if #labels >= 2 and not string.match(host, "^%d+%.%d+%.%d+%.%d+$") then
		local n = #labels
		if #labels[n] == 2 and #labels[n - 1] <= 3 and n >= 3 then
			return labels[n - 2]
		end
		return labels[n - 1]
	end
	return labels[1] or host
end

function M.site_zoom_list(): { { host: string, zoom: number } }
	local out = {}
	for host, z in zooms:get() do
		table.insert(out, { host = host, zoom = z })
	end
	table.sort(out, function(a, b)
		return a.host < b.host
	end)
	return out
end

function M.history(profile: string): { Visit }
	return visits:get()[profile] or {}
end

function M.forget(profile: string, url: string)
	local next: { Visit } = {}
	for _, v in kept(profile) do
		if v.url ~= url then
			table.insert(next, v)
		end
	end
	keep(profile, next)
end

function M.clear_history(profile: string, since: number?)
	if not since then
		keep(profile, nil)
		return
	end
	local next: { Visit } = {}
	for _, v in kept(profile) do
		if v.at < since then
			table.insert(next, v)
		end
	end
	keep(profile, next)
end

function M.short(url: string): string
	local s = string.gsub(url, "^https?://", "")
	s = string.gsub(s, "^www%.", "")
	if string.sub(s, -1) == "/" and not string.find(string.sub(s, 1, -2), "/", 1, true) then
		s = string.sub(s, 1, -2)
	end
	return s
end

function M.suggest(profile: string, text: string, n: number): { Visit }
	local q = string.lower(string.match(text, "^%s*(.-)%s*$") or "")
	if q == "" then
		return {}
	end
	local words = {}
	for w in string.gmatch(q, "%S+") do
		table.insert(words, w)
	end
	local starts: { Visit } = {}
	local holds: { Visit } = {}
	for _, v in M.history(profile) do
		local short = string.lower(M.short(v.url))
		if string.sub(short, 1, #q) == q then
			table.insert(starts, v)
		else
			local hay = `{short} {string.lower(v.title or "")}`
			local all = true
			for _, w in words do
				if not string.find(hay, w, 1, true) then
					all = false
					break
				end
			end
			if all then
				table.insert(holds, v)
			end
		end
	end
	local function rank(a: Visit, b: Visit): boolean
		local ca, cb = a.count or 1, b.count or 1
		if ca ~= cb then
			return ca > cb
		end
		return a.at > b.at
	end
	table.sort(starts, rank)
	table.sort(holds, rank)
	local out: { Visit } = {}
	for _, list in { starts, holds } do
		for _, v in list do
			if #out >= n then
				return out
			end
			table.insert(out, v)
		end
	end
	return out
end

return M
