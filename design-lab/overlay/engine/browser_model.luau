--!nonstrict
local SavedNames = require("./saved_names")
-- Live browser model (parity 122-127, 137, 155). Pure: no ui, no zeron.
--
-- A browser layer is a frame whose the file format stash holds a file format `browser` node:
--   frame[KEY] = { node = { type = "browser", url, deviceId?, zoom?, scrollX?, scrollY? } }
-- That is exactly what the file format import makes (engine/design_file.luau Imp:placeholder) and
-- what the file format export writes back (Exp:unplace), so a layer made here round-trips
-- to the file format as a browser node, and an imported one goes live without conversion.
--
-- Everything that decides what may load lives here so it can be tested
-- without a window: address resolution, origin scope, per-preview visits,
-- page state without secrets, device sizes, presentation layout, the HTML a
-- pasted artifact becomes.

local M = {}

M.STASH = SavedNames.KEY
M.PROFILE = "design-lab-browser"
M.PRIVATE_PROFILE = "ephemeral"
M.RESPONSIVE_W = 1200 -- the format's default responsive width (iT)
M.RESPONSIVE_H = 800
M.GAP = 8 -- the format's presentation inset and gap (X7)
M.MAX_VISITS = 50
M.MAX_RECENT = 12
M.MAX_STATES = 64
M.ZOOM_MAX = 1.5

-- the format's three ids first (hn), so imported documents keep their device.
M.DEVICES = {
	{ id = "responsive", label = "Responsive", platform = "desktop", mobile = false },
	{ id = "phone", label = "Phone", w = 390, h = 844, platform = "ios", mobile = true, model = "iPhone" },
	{ id = "tablet-landscape", label = "Tablet", w = 1180, h = 820, platform = "ios", mobile = true, model = "iPad" },
	{ id = "tablet", label = "Tablet portrait", w = 820, h = 1180, platform = "ios", mobile = true, model = "iPad" },
	{ id = "laptop", label = "Laptop", w = 1280, h = 800, platform = "desktop", mobile = false },
	{ id = "desktop", label = "Desktop", w = 1440, h = 900, platform = "desktop", mobile = false },
}
local BY_ID = {}
for _, d in M.DEVICES do
	BY_ID[d.id] = d
end

function M.device(id: any): any
	return BY_ID[if type(id) == "string" then id else "responsive"] or BY_ID.responsive
end

function M.fixed(d: any): boolean
	return type(d) == "table" and type(d.w) == "number" and type(d.h) == "number"
end

-- the format's user agents (browser-import/device-user-agent.js), nil for desktop.
function M.user_agent(d: any): string?
	if not d or d.platform == "desktop" then
		return nil
	end
	if d.platform == "ios" then
		local model = if d.model == "iPad" then "iPad" else "iPhone"
		local cpu = if model == "iPad" then "CPU OS 26_0" else "CPU iPhone OS 26_0"
		return `Mozilla/5.0 ({model}; {cpu} like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Mobile/15E148 Safari/604.1`
	end
	return "Mozilla/5.0 (Linux; Android 16) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0 Mobile Safari/537.36"
end

-- the file format clamps page zoom to 0.1 on a fixed device, 0.25 responsive, up to 1.5.
function M.clamp_zoom(device_id: any, z: any): number
	local lo = if M.fixed(M.device(device_id)) then 0.1 else 0.25
	local n = if type(z) == "number" and z == z then z else 1
	return math.clamp(n, lo, M.ZOOM_MAX)
end

local ZOOM_STEPS = { 0.25, 0.33, 0.5, 0.67, 0.75, 0.8, 0.9, 1, 1.1, 1.25, 1.5 }
function M.step_zoom(device_id: any, z: number, dir: number): number
	local cur = M.clamp_zoom(device_id, z)
	if dir > 0 then
		for _, s in ZOOM_STEPS do
			if s > cur + 1e-6 then
				return M.clamp_zoom(device_id, s)
			end
		end
		return M.ZOOM_MAX
	end
	for i = #ZOOM_STEPS, 1, -1 do
		if ZOOM_STEPS[i] < cur - 1e-6 then
			return M.clamp_zoom(device_id, ZOOM_STEPS[i])
		end
	end
	return M.clamp_zoom(device_id, 0)
end

------------------------------------------------------------------------------
-- URLs

export type Url = { scheme: string, user: string?, host: string, port: string?, path: string, query: string?, fragment: string? }

function M.parse(url: any): Url?
	if type(url) ~= "string" or #url > 8192 or string.find(url, "[%s%c]") then
		return nil
	end
	local scheme, rest = string.match(url, "^(%a[%w+.-]*):(.*)$")
	if not scheme then
		return nil
	end
	scheme = string.lower(scheme)
	local frag: string? = nil
	local hash = string.find(rest, "#", 1, true)
	if hash then
		frag = string.sub(rest, hash + 1)
		rest = string.sub(rest, 1, hash - 1)
	end
	local query: string? = nil
	local q = string.find(rest, "?", 1, true)
	if q then
		query = string.sub(rest, q + 1)
		rest = string.sub(rest, 1, q - 1)
	end
	local out: Url = { scheme = scheme, host = "", path = rest, query = query, fragment = frag }
	local auth, path = string.match(rest, "^//([^/]*)(.*)$")
	if auth then
		local user, hostport = string.match(auth, "^(.*)@(.*)$")
		if user then
			out.user = user
			auth = hostport
		end
		local host, port = string.match(auth, "^(%[[^%]]*%]):?(%d*)$")
		if not host then
			host, port = string.match(auth, "^([^:]*):?(%d*)$")
		end
		if not host then
			return nil
		end
		out.host = string.lower(host)
		out.port = if port ~= "" then port else nil
		out.path = path
	end
	return out
end

function M.format(u: Url): string
	local s = u.scheme .. ":"
	if u.host ~= "" or u.scheme == "file" or u.scheme == "http" or u.scheme == "https" then
		s ..= "//" .. (if u.user then u.user .. "@" else "") .. u.host .. (if u.port then ":" .. u.port else "")
	end
	s ..= u.path
	if u.query then
		s ..= "?" .. u.query
	end
	if u.fragment then
		s ..= "#" .. u.fragment
	end
	return s
end

local DEFAULT_PORT = { http = "80", https = "443" }

-- "https://example.com", "http://localhost:3000", "file://" (the project's
-- files share one origin), nil for anything else.
function M.origin(url: any): string?
	local u = M.parse(url)
	if not u then
		return nil
	end
	if u.scheme == "http" or u.scheme == "https" then
		if u.host == "" then
			return nil
		end
		local port = if u.port and u.port ~= DEFAULT_PORT[u.scheme] then ":" .. u.port else ""
		return u.scheme .. "://" .. u.host .. port
	elseif u.scheme == "file" then
		return "file://"
	end
	return nil
end

function M.is_local_host(host: string?): boolean
	if type(host) ~= "string" then
		return false
	end
	host = string.lower(host)
	return host == "localhost" or host == "[::1]" or host == "0.0.0.0"
		or string.match(host, "^127%.%d+%.%d+%.%d+$") ~= nil
		or string.match(host, "%.localhost$") ~= nil
end

function M.host_of(url: any): string
	local u = M.parse(url)
	if not u then
		return "No address"
	end
	if u.scheme == "file" then
		return string.match(u.path, "([^/]+)$") or "Local file"
	end
	if u.scheme == "about" then
		return "Blank page"
	end
	return if u.host ~= "" then u.host .. (if u.port then ":" .. u.port else "") else url
end

local function encode(s: string): string
	return (string.gsub(s, "[^%w%-_%.~]", function(c)
		return string.format("%%%02X", string.byte(c))
	end))
end
M.encode = encode

-- Collapses "." and "..": nil when ".." climbs above the start.
local function normalize_path(path: string): string?
	local parts = {}
	for seg in string.gmatch(path, "[^/]+") do
		if seg == ".." then
			if #parts == 0 then
				return nil
			end
			table.remove(parts)
		elseif seg ~= "." then
			table.insert(parts, seg)
		end
	end
	return table.concat(parts, "/")
end
M.normalize_path = normalize_path

local function file_url(abs: string): string
	local enc = string.gsub(abs, "[^%w%-_%.~/]", function(c)
		return string.format("%%%02X", string.byte(c))
	end)
	return "file://" .. enc
end

local function decode(s: string): string
	return (string.gsub(s, "%%(%x%x)", function(h)
		return string.char(tonumber(h, 16) :: number)
	end))
end

-- Inside the project folder (a file: URL or an absolute path)?
function M.inside(root: string?, url: string): boolean
	if type(root) ~= "string" or root == "" then
		return false
	end
	local u = M.parse(url)
	if not u or u.scheme ~= "file" then
		return false
	end
	local path = decode(u.path)
	if string.find(path, "/%.%.?/") or string.find(path, "/%.%.?$") then
		return false
	end
	local base = string.gsub(root, "/+$", "")
	return path == base or string.sub(path, 1, #base + 1) == base .. "/"
end

export type Resolved = { ok: boolean, url: string?, kind: string?, why: string? }
export type ResolveCtx = { root: string?, previews: { any }?, search: string? }

M.SEARCH = "https://duckduckgo.com/?q="

-- What the address field opens. Kinds: "web", "local" (localhost and other
-- loopback hosts), "project" (a file in the project folder), "preview" (a
-- running agent preview), "search", "blank". Refused: javascript:, data:,
-- other schemes, files outside the project folder.
function M.resolve(input: any, ctx: ResolveCtx?): Resolved
	local c: ResolveCtx = ctx or {}
	if type(input) ~= "string" then
		return { ok = false, why = "Enter an address" }
	end
	local s = string.gsub(string.gsub(input, "^%s+", ""), "%s+$", "")
	if s == "" then
		return { ok = false, why = "Enter an address" }
	end
	if #s > 4096 then
		return { ok = false, why = "That address is too long" }
	end
	local lower = string.lower(s)
	if lower == "about:blank" then
		return { ok = true, url = "about:blank", kind = "blank" }
	end
	-- a running agent preview by name ("preview:web" or its exact name)
	for _, p in c.previews or {} do
		if type(p) == "table" and type(p.url) == "string" and type(p.name) == "string" then
			if lower == "preview:" .. string.lower(p.name) or lower == string.lower(p.name) then
				local r = M.resolve(p.url, { root = c.root })
				if r.ok then
					return { ok = true, url = r.url, kind = "preview" }
				end
			end
		end
	end
	local scheme = string.match(lower, "^(%a[%w+.-]*):")
	if scheme == "http" or scheme == "https" then
		local u = M.parse(s)
		if not u or u.host == "" then
			return { ok = false, why = "That address is not valid" }
		end
		return { ok = true, url = M.format(u), kind = if M.is_local_host(u.host) then "local" else "web" }
	elseif scheme == "file" then
		if not c.root then
			return { ok = false, why = "Choose a project folder first" }
		end
		if not M.inside(c.root, s) then
			return { ok = false, why = "Only files in the project folder open here" }
		end
		return { ok = true, url = s, kind = "project" }
	end
	-- project-relative HTML: ./x, ../x inside, /x from the project, x.html
	local first_seg = string.match(lower, "^([^/]*)/") or ""
	local hostlike = string.find(first_seg, ".", 1, true) ~= nil and not string.match(first_seg, "%.x?html?$") and first_seg ~= "." and first_seg ~= ".."
	local relative = string.match(s, "^%./") or string.match(s, "^%.%./") or (string.sub(s, 1, 1) == "/" and string.sub(s, 1, 2) ~= "//")
		or (string.match(lower, "%.x?html?$") and not string.find(s, ":", 1, true) and not hostlike and (string.find(s, "/", 1, true) or not string.find(s, "%s")))
	if relative and not (scheme and scheme ~= "") then
		if not c.root then
			return { ok = false, why = "Choose a project folder first" }
		end
		local root = string.gsub(c.root, "/+$", "")
		local rel = s
		if string.sub(rel, 1, #root + 1) == root .. "/" then
			rel = string.sub(rel, #root + 2)
		end
		local p = normalize_path(rel)
		if not p then
			return { ok = false, why = "Only files in the project folder open here" }
		end
		if p == "" then
			p = "index.html"
		end
		return { ok = true, url = file_url(root .. "/" .. p), kind = "project" }
	end
	if scheme and not string.match(lower, "^[%w%.%-]+:%d") then
		return { ok = false, why = "Only web, localhost and project addresses open here" }
	end
	-- localhost:3000, 127.0.0.1:8080/x
	local host = string.match(lower, "^([^/?#:]+)")
	if host and M.is_local_host(host) then
		local u = M.parse("http://" .. s)
		if u then
			return { ok = true, url = M.format(u), kind = "local" }
		end
	end
	-- example.com, sub.example.dev/path
	if not string.find(s, "%s") and host and string.match(host, "^[%w%-]+%.[%w%.%-]*%a$") then
		local u = M.parse("https://" .. s)
		if u then
			return { ok = true, url = M.format(u), kind = "web" }
		end
	end
	return { ok = true, url = (c.search or M.SEARCH) .. encode(s), kind = "search" }
end

------------------------------------------------------------------------------
-- Scope: the origins a live page may show. Anything else is stopped and
-- offered to the person (allow, open outside, stay).

export type Scope = { [string]: boolean }

local function twin(origin: string): string?
	local scheme, host, port = string.match(origin, "^(https?)://([^:/]+)(.*)$")
	if not scheme then
		return nil
	end
	if host == "localhost" then
		return scheme .. "://127.0.0.1" .. port
	elseif host == "127.0.0.1" then
		return scheme .. "://localhost" .. port
	end
	return nil
end

function M.scope_for(url: any, extra: { string }?): Scope
	local s: Scope = {}
	local o = M.origin(url)
	if o then
		s[o] = true
		local t = twin(o)
		if t then
			s[t] = true
		end
	end
	for _, e in extra or {} do
		local eo = M.origin(e) or e
		if type(eo) == "string" and string.match(eo, "^%a[%w+.-]*://") then
			s[eo] = true
		end
	end
	return s
end

function M.in_scope(scope: Scope?, url: any): boolean
	if type(url) ~= "string" then
		return false
	end
	if url == "about:blank" or string.sub(url, 1, 12) == "about:srcdoc" then
		return true
	end
	if not scope then
		return false
	end
	local o = M.origin(url)
	return o ~= nil and scope[o] == true
end

function M.allow(scope: Scope, url: any): Scope
	local out = table.clone(scope)
	local o = M.origin(url)
	if o then
		out[o] = true
		local t = twin(o)
		if t then
			out[t] = true
		end
	end
	return out
end

function M.scope_list(scope: Scope?): { string }
	local out = {}
	for o, on in scope or {} do
		if on then
			table.insert(out, o)
		end
	end
	table.sort(out)
	return out
end

-- What to do with a navigation the page starts: "allow" in scope, "ask"
-- for another http(s) or project origin, "block" for anything else.
function M.navigation(scope: Scope?, url: any): string
	if M.in_scope(scope, url) then
		return "allow"
	end
	local o = M.origin(url)
	if o and o ~= "file://" then
		return "ask"
	end
	return "block"
end

-- the format's pop-up prompt (browser-popups.js): Open popup, Cancel, Open here,
-- and Open on canvas where there is a canvas.
function M.popup_choices(url: any, can_canvas: boolean): { any }
	local list = {
		{ id = "popup", label = "Open popup" },
		{ id = "here", label = "Open here" },
	}
	if can_canvas then
		table.insert(list, { id = "canvas", label = "Open on canvas" })
	end
	if M.origin(url) and M.origin(url) ~= "file://" then
		table.insert(list, { id = "external", label = "Open in system browser" })
	end
	table.insert(list, { id = "cancel", label = "Cancel" })
	return list
end

------------------------------------------------------------------------------
-- Page state without secrets (126). Query values and fragments that look like
-- credentials, and user:password@, never reach a document or the store; form
-- contents are never read at all.

local SENSITIVE = {
	"token", "auth", "secret", "password", "passwd", "pass", "pwd", "session", "sess", "sid", "code", "state",
	"sig", "signature", "jwt", "otp", "key", "credential", "cred", "nonce", "ticket", "saml",
}

function M.sensitive_name(name: string): boolean
	local n = string.lower(decode(name))
	n = string.gsub(n, "[%-_%.%[%]]", "")
	for _, w in SENSITIVE do
		if n == w or string.find(n, w, 1, true) then
			return true
		end
	end
	return false
end

function M.strip_sensitive(url: any): string?
	local u = M.parse(url)
	if not u then
		return nil
	end
	u.user = nil
	if u.query then
		local keep = {}
		for pair in string.gmatch(u.query, "[^&]+") do
			local name = string.match(pair, "^([^=]*)") or pair
			if not M.sensitive_name(name) then
				table.insert(keep, pair)
			end
		end
		u.query = if #keep > 0 then table.concat(keep, "&") else nil
	end
	if u.fragment and (string.find(string.lower(u.fragment), "=", 1, true)) then
		-- (OAuth implicit flows put tokens in the fragment)
		local keep = {}
		for pair in string.gmatch(u.fragment, "[^&]+") do
			local name = string.match(pair, "^([^=]*)") or pair
			if not M.sensitive_name(name) then
				table.insert(keep, pair)
			end
		end
		u.fragment = if #keep > 0 then table.concat(keep, "&") else nil
	end
	return M.format(u)
end

local function num(v: any, lo: number, hi: number): number
	if type(v) ~= "number" or v ~= v then
		return 0
	end
	return math.clamp(math.floor(v + 0.5), lo, hi)
end

export type PageState = { src: string, scrollX: number, scrollY: number, zoom: number?, at: number? }

function M.page_state(url: any, scroll: any, zoom: any, at: number?): PageState?
	local src = M.strip_sensitive(url)
	if not src or not M.origin(src) then
		return nil
	end
	local sx = if type(scroll) == "table" then scroll.x or scroll[1] else 0
	local sy = if type(scroll) == "table" then scroll.y or scroll[2] else 0
	return {
		src = src,
		scrollX = num(sx, 0, 1e6),
		scrollY = num(sy, 0, 1e6),
		zoom = if type(zoom) == "number" and zoom == zoom then math.clamp(zoom, 0.1, M.ZOOM_MAX) else nil,
		at = at,
	}
end

-- The scroll to restore when `url` loads: only for the same page (the format's
-- loadBrowserPageState compares the src).
function M.restore_for(state: any, url: any): PageState?
	if type(state) ~= "table" or type(state.src) ~= "string" then
		return nil
	end
	local src = M.strip_sensitive(url)
	if src == state.src and ((state.scrollX or 0) > 0 or (state.scrollY or 0) > 0) then
		return state
	end
	return nil
end

-- Keeps at most `max` states, newest first.
function M.prune_states(states: { [string]: any }, max: number?): { [string]: any }
	local keys = {}
	for k, v in states do
		if type(v) == "table" then
			table.insert(keys, k)
		end
	end
	table.sort(keys, function(a, b)
		return (states[a].at or 0) > (states[b].at or 0)
	end)
	local out = {}
	for i, k in keys do
		if i > (max or M.MAX_STATES) then
			break
		end
		out[k] = states[k]
	end
	return out
end

-- The script the page runs to report its scroll (and to restore one). It
-- reads window scroll offsets only.
function M.scroll_script(): string
	return "(function(){try{var t=null;function s(){window.zgx&&window.zgx.postMessage({kind:'design-lab.browser',t:'scroll',x:Math.round(window.scrollX),y:Math.round(window.scrollY)})}"
		.. "if(!window.__dlScroll){window.__dlScroll=1;window.addEventListener('scroll',function(){clearTimeout(t);t=setTimeout(s,250)},{passive:true})}s()}catch(e){}})()"
end

function M.restore_script(state: any): string
	return string.format("window.scrollTo(%d,%d)", num(state.scrollX, 0, 1e6), num(state.scrollY, 0, 1e6))
end

------------------------------------------------------------------------------
-- Visits per preview (125): newest first, one entry per address.

export type Visit = { url: string, title: string?, at: number? }

function M.visit(list: { Visit }?, url: any, title: any, at: number?, max: number?): { Visit }
	local src = M.strip_sensitive(url)
	local out: { Visit } = {}
	if not src or src == "about:blank" then
		return table.clone(list or {})
	end
	table.insert(out, { url = src, title = if type(title) == "string" and title ~= "" then string.sub(title, 1, 200) else nil, at = at })
	for _, v in list or {} do
		if type(v) == "table" and v.url ~= src and #out < (max or M.MAX_VISITS) then
			table.insert(out, v)
		elseif type(v) == "table" and v.url == src and out[1].title == nil then
			out[1].title = v.title
		end
	end
	return out
end

function M.forget(list: { Visit }?, url: string): { Visit }
	local out = {}
	for _, v in list or {} do
		if v.url ~= url then
			table.insert(out, v)
		end
	end
	return out
end

------------------------------------------------------------------------------
-- Browser layers

function M.browser_of(node: any): any
	if type(node) ~= "table" then
		return nil
	end
	local st = node[M.STASH]
	if type(st) == "table" and type(st.node) == "table" and st.node.type == "browser" then
		return st.node
	end
	return nil
end

-- The layer's size for a device at a page zoom, as the format's setDevice: a fixed
-- device makes the layer its size times the zoom; responsive keeps the width
-- the layer had (or 1200 × zoom when it came from a fixed device).
function M.size_for(device_id: any, zoom: any, was: { w: number, h: number }?, from_fixed: boolean?): (number, number)
	local d = M.device(device_id)
	local z = M.clamp_zoom(device_id, zoom)
	if M.fixed(d) then
		return d.w * z, d.h * z
	end
	if was and not from_fixed then
		return was.w, was.h
	end
	return M.RESPONSIVE_W * z, (if was then was.h else M.RESPONSIVE_H * z)
end

-- The page's CSS viewport inside a layer `w` × `h` at page zoom `z`.
function M.viewport(device_id: any, zoom: any, w: number, h: number): (number, number)
	local d = M.device(device_id)
	local z = M.clamp_zoom(device_id, zoom)
	if M.fixed(d) then
		return d.w, d.h
	end
	return math.max(1, w / z), math.max(1, h / z)
end

local STROKE = { fill = "#D1D5DB", thickness = 1, align = "inside" }

-- The stand-in drawn when the page isn't live: the same parts the file format import
-- draws (bar, dots, address, globe, host), so frozen layers look alike.
function M.standin(url: string?, device_id: string?): { any }
	local dots = {}
	for i, c in { "#F87171", "#FBBF24", "#34D399" } do
		table.insert(dots, { type = "ellipse", name = "dot" .. i, width = 8, height = 8, fill = c })
	end
	table.insert(dots, { type = "text", name = "url", content = if url and url ~= "" then string.sub(url, 1, 200) else "No address", fontSize = 11, fill = "#6B7280", textGrowth = "fixed-width", width = "fill_container" })
	local body = {
		{ type = "icon", name = "globe", icon = "lucide:globe", width = 24, height = 24, fill = "#9CA3AF" },
		{ type = "text", name = "host", content = M.host_of(url), fontSize = 14, fontWeight = "600", fill = "#374151" },
	}
	if device_id and device_id ~= "responsive" then
		table.insert(body, { type = "text", name = "device", content = M.device(device_id).label, fontSize = 12, fill = "#6B7280" })
	end
	table.insert(body, { type = "text", name = "status", content = "Live page not loaded", fontSize = 12, fill = "#9CA3AF" })
	return {
		{ type = "frame", name = "bar", layout = "horizontal", gap = 6, alignItems = "center", padding = { 0, 12 }, width = "fill_container", height = 32, fill = "#F3F4F6", children = dots },
		{ type = "frame", name = "page", layout = "vertical", gap = 6, alignItems = "center", justifyContent = "center", width = "fill_container", height = "fill_container", children = body },
	}
end

-- A new browser layer (an insert op's node).
function M.layer(url: string?, device_id: string?, zoom: number?, size: { w: number, h: number }?): any
	local dev = if device_id and BY_ID[device_id] then device_id else "responsive"
	local z = M.clamp_zoom(dev, zoom or 1)
	local w, h = M.size_for(dev, z, size, false)
	local pn: any = { type = "browser", url = url or "" }
	if dev ~= "responsive" then
		pn.deviceId = dev
	end
	if z ~= 1 then
		pn.zoom = z
	end
	return {
		type = "frame",
		name = M.host_of(url),
		width = math.floor(w + 0.5),
		height = math.floor(h + 0.5),
		fill = "#FFFFFF",
		cornerRadius = 8,
		clip = true,
		layout = "vertical",
		stroke = table.clone(STROKE),
		[M.STASH] = { node = pn },
		children = M.standin(url, dev),
	}
end

-- The update op's props for a change of url / device / zoom / scroll on a
-- browser layer `node` (a full node with its stash). nil when nothing
-- changes. Unknown stash keys (the format's own) are kept.
function M.change(node: any, changes: { [string]: any }): any?
	local pn = M.browser_of(node)
	if not pn then
		return nil
	end
	local st = table.clone(node[M.STASH])
	local nn = table.clone(pn)
	local props: any = {}
	local changed = false
	if changes.url ~= nil and changes.url ~= nn.url then
		nn.url = changes.url
		changed = true
		props.name = M.host_of(changes.url)
	end
	local was_dev = nn.deviceId or "responsive"
	local dev = if changes.deviceId ~= nil then (if BY_ID[changes.deviceId] then changes.deviceId else "responsive") else was_dev
	local z = M.clamp_zoom(dev, if changes.zoom ~= nil then changes.zoom else (nn.zoom or 1))
	if dev ~= was_dev or z ~= M.clamp_zoom(was_dev, nn.zoom or 1) then
		local w, h = M.size_for(dev, z, { w = tonumber(node.width) or M.RESPONSIVE_W, h = tonumber(node.height) or M.RESPONSIVE_H }, M.fixed(M.device(was_dev)))
		if not M.fixed(M.device(dev)) and dev == was_dev then
			-- responsive zoom keeps the layer and changes what fits in it
			w, h = tonumber(node.width) or w, tonumber(node.height) or h
		end
		props.width = math.floor(w + 0.5)
		props.height = math.floor(h + 0.5)
		nn.deviceId = if dev == "responsive" then nil else dev
		nn.zoom = if z == 1 then nil else z
		changed = true
	end
	for _, k in { "scrollX", "scrollY" } do
		if changes[k] ~= nil then
			local v = num(changes[k], 0, 1e6)
			local now = if v == 0 then nil else v
			if nn[k] ~= now then
				nn[k] = now
				changed = true
			end
		end
	end
	if not changed then
		return nil
	end
	st.node = nn
	props[M.STASH] = st
	return props
end

------------------------------------------------------------------------------
-- Presentation (127, 155): the format's vlt/ylt. Browsers side by side in `area`,
-- 8 points inset and apart; a fixed device fits (never past 100 %),
-- responsive takes its actual size (no larger than the area) or fills.

export type Rect = { x: number, y: number, w: number, h: number }

function M.present_layout(area: Rect, items: { any }, mode: string): { any }
	local n = #items
	if n == 0 then
		return {}
	end
	local r = { x = area.x + M.GAP, y = area.y + M.GAP, w = area.w - 2 * M.GAP, h = area.h - 2 * M.GAP }
	local cw = (r.w - M.GAP * (n - 1)) / n
	local out = {}
	for i, it in items do
		local cell = { x = r.x + (i - 1) * (cw + M.GAP), y = r.y, w = cw, h = r.h }
		local d = M.device(it.deviceId)
		local w, h, vw, vh, scale
		if M.fixed(d) then
			local s = math.min(1, cell.w / d.w, cell.h / d.h)
			w, h, vw, vh, scale = d.w * s, d.h * s, d.w, d.h, s
		elseif mode == "fill" then
			w, h = cell.w, cell.h
			vw, vh, scale = w, h, 1
		else
			local view = it.viewport or { w = M.RESPONSIVE_W, h = M.RESPONSIVE_H }
			w, h = math.min(cell.w, view.w), math.min(cell.h, view.h)
			vw, vh, scale = w, h, 1
		end
		table.insert(out, {
			rect = { x = cell.x + (cell.w - w) / 2, y = cell.y + (cell.h - h) / 2, w = math.max(0, w), h = math.max(0, h) },
			viewport = { w = math.max(1, vw), h = math.max(1, vh) },
			scale = scale,
		})
	end
	return out
end

-- Where a browser layer shows on the board: its screen rectangle, the page
-- laid out at its CSS viewport and drawn scaled by the camera, so the page's
-- breakpoints never follow canvas zoom (124).
function M.board_frame(bounds: { number }, view: any, device_id: any, zoom: any): any?
	if type(bounds) ~= "table" or type(view) ~= "table" or not view.zoom or view.zoom <= 0 then
		return nil
	end
	local z = M.clamp_zoom(device_id, zoom)
	local w, h = bounds[3], bounds[4]
	local vw, vh = M.viewport(device_id, z, w, h)
	return {
		x = view.x + bounds[1] * view.zoom,
		y = view.y + bounds[2] * view.zoom,
		w = w * view.zoom,
		h = h * view.zoom,
		vw = vw,
		vh = vh,
		-- the page node is vw × vh points, drawn at this scale
		scale = view.zoom * (w / vw),
	}
end

-- Whether a rectangle is mostly outside the visible board (frame it then).
function M.offscreen(r: any, size: { w: number, h: number }): boolean
	if not r then
		return true
	end
	local ix = math.max(0, math.min(r.x + r.w, size.w) - math.max(r.x, 0))
	local iy = math.max(0, math.min(r.y + r.h, size.h) - math.max(r.y, 0))
	local area = math.max(1, r.w * r.h)
	return (ix * iy) / area < 0.6 or r.w < 120 or r.h < 80
end

------------------------------------------------------------------------------
-- Runtime: several independent pages, frozen previews, Play.

-- The session to freeze when more than `max` run: the one focused longest
-- ago (last in `order`, most recent first) that isn't `keep`.
function M.evict(order: { string }, max: number, keep: string?): string?
	if #order <= math.max(1, max) then
		return nil
	end
	for i = #order, 1, -1 do
		if order[i] ~= keep then
			return order[i]
		end
	end
	return nil
end

-- Lab settings of a browser layer, beside the format's node in the stash (never
-- exported to design file): keepPreview (opt-in: a captured preview is saved into
-- the Design), playLive (opt-in: Play may make the page live on a click),
-- preview = { url = "media:…", w, h, page, at } (what was kept).
function M.lab_of(node: any): any
	local st = type(node) == "table" and node[M.STASH]
	return if type(st) == "table" and type(st.lab) == "table" then st.lab else {}
end

-- The update props setting lab `fields` (false/nil drop a key), or nil.
function M.lab_change(node: any, fields: { [string]: any }): any?
	if not M.browser_of(node) then
		return nil
	end
	local st = table.clone(node[M.STASH])
	local lab = table.clone(M.lab_of(node))
	local changed = false
	for k, v in fields do
		local now = if v == false then nil else v
		if lab[k] ~= now then
			lab[k] = now
			changed = true
		end
	end
	if not changed then
		return nil
	end
	st.lab = if next(lab) then lab else nil
	return { [M.STASH] = st }
end

M.PREVIEW_MAX_B64 = 8 * 1024 * 1024 -- a viewport PNG at 2x, with room
M.PREVIEW_CACHE_N = 12
M.PREVIEW_CACHE_BYTES = 32 * 1024 * 1024

-- Counts filled fields a preview must never be taken over: passwords,
-- payment and one-time codes, and fields named like secrets. (Lane 20's
-- picture already draws fields empty; this refuses the capture outright.)
function M.sensitive_probe(): string
	return [[(function(){var n=0,re=/pass|pwd|secret|token|otp|cvv|cvc|card|ccnum|iban|ssn|pin/i;
document.querySelectorAll('input,textarea').forEach(function(e){var t=(e.type||'').toLowerCase(),
a=(e.getAttribute('autocomplete')||'').toLowerCase(),nm=(e.name||'')+' '+(e.id||'');
if(!e.value)return;if(t==='password'||/^cc-|one-time-code|password/.test(a)||re.test(nm))n++;});return n})()]]
end

-- Checks lane 20's screenshot result for session `s` (its scope, the page's
-- address now): a PNG data URL within the cap, readable, of this page's
-- origin. Returns the preview { dataUrl, b64, bytes, w, h, url, title, at }.
function M.preview_check(shot: any, scope: any, page_url: any, at: number?): (any?, string?)
	if type(shot) ~= "table" then
		return nil, "The page gave no picture"
	end
	if shot.tainted then
		return nil, "The page has pictures from other sites that can't be read"
	end
	local data = shot.dataUrl
	local b64 = type(data) == "string" and string.match(data, "^data:image/png;base64,([%w%+/=]+)$")
	if not b64 then
		return nil, "The picture isn't a PNG"
	end
	if #b64 > M.PREVIEW_MAX_B64 then
		return nil, "The picture is too large to keep as a preview"
	end
	local w, h = tonumber(shot.width), tonumber(shot.height)
	if not w or not h or w < 1 or h < 1 then
		return nil, "The picture is empty"
	end
	local page = M.origin(page_url)
	local from = M.origin(shot.url)
	if not page or from ~= page or not M.in_scope(scope, shot.url) then
		return nil, "The page changed while the picture was taken"
	end
	return {
		dataUrl = data,
		b64 = b64,
		bytes = #b64,
		w = w,
		h = h,
		url = M.strip_sensitive(shot.url),
		title = if type(shot.title) == "string" then string.sub(shot.title, 1, 200) else "",
		at = at or os.time(),
	}, nil
end

-- A bounded in-memory cache of previews: { by = {key → preview}, order, bytes }.
function M.preview_cache(): any
	return { by = {}, order = {}, bytes = 0 }
end

function M.preview_put(c: any, key: string, p: any, max_n: number?, max_bytes: number?)
	M.preview_drop(c, key)
	c.by[key] = p
	table.insert(c.order, 1, key)
	c.bytes += p.bytes or 0
	local n, cap = max_n or M.PREVIEW_CACHE_N, max_bytes or M.PREVIEW_CACHE_BYTES
	while #c.order > 1 and (#c.order > n or c.bytes > cap) do
		M.preview_drop(c, c.order[#c.order])
	end
end

function M.preview_drop(c: any, key: string)
	local p = c.by[key]
	if p then
		c.by[key] = nil
		c.bytes -= p.bytes or 0
		local i = table.find(c.order, key)
		if i then
			table.remove(c.order, i)
		end
	end
end

-- What keeping (`media` a "media:" url) or dropping (nil) a preview changes
-- in browser layer `node` (an engine node with its children): the "page"
-- part shows the picture and hides the stand-in text, or goes back. A list
-- of { id, props }; `null` is the engine's null value.
function M.preview_ops(node: any, media: string?, meta: any?, null: any): ({ any }?, string?)
	if not M.browser_of(node) or type(node.id) ~= "string" then
		return nil, "That isn't a browser layer"
	end
	local page = nil
	for _, c in node.children or {} do
		if type(c) == "table" and c.name == "page" and type(c.id) == "string" then
			page = c
			break
		end
	end
	if not page then
		return nil, "This browser layer has no page part to show a preview in"
	end
	local ops = {}
	table.insert(ops, { id = page.id, props = { fill = if media then { type = "image", url = media, mode = "cover" } else null } })
	for _, c in page.children or {} do
		if type(c) == "table" and type(c.id) == "string" then
			table.insert(ops, { id = c.id, props = { enabled = if media then false else null } })
		end
	end
	local lab = table.clone(M.lab_of(node))
	lab.preview = if media and type(meta) == "table"
		then { url = media, w = meta.w, h = meta.h, page = M.strip_sensitive(meta.url), at = meta.at }
		else nil
	local st = table.clone(node[M.STASH])
	st.lab = if next(lab) then lab else nil
	table.insert(ops, { id = node.id, props = { [M.STASH] = st } })
	return ops, nil
end

-- Whether Play may make a layer (its address, its lab settings) live on a
-- click: the person allowed it for the layer, and it is a web or local page.
function M.play_allowed(url: any, lab: any): (boolean, string?)
	if type(lab) ~= "table" or lab.playLive ~= true then
		return false, "Live in Play is off for this layer"
	end
	local r = M.resolve(url, {})
	if not r.ok or (r.kind ~= "web" and r.kind ~= "local") then
		return false, "Only web and localhost pages go live in Play"
	end
	return true, nil
end

-- The browser layers in a Play draw root's flat node list (`nodes`, each
-- { id, n, hidden }); `layer_of(id)` names a browser layer, `bounds(it)`
-- gives its canvas box. Hidden ones and their insides are left out.
function M.play_entries(nodes: { any }, hide: { [string]: boolean }?, layer_of: (string) -> any?, bounds: (any) -> (number, number, number, number), cap: number?): { any }
	local out = {}
	local skip_to = 0
	for i, it in nodes do
		if i <= skip_to or type(it) ~= "table" then
			continue
		end
		if it.hidden or (hide and type(it.id) == "string" and hide[it.id]) then
			skip_to = i + (it.n or 0)
			continue
		end
		local l = type(it.id) == "string" and layer_of(it.id) or nil
		if l then
			local x, y, w, h = bounds(it)
			if w > 0 and h > 0 then
				table.insert(out, { id = it.id, layer = l, box = { x, y, w, h } })
				if #out >= (cap or 8) then
					break
				end
			end
			skip_to = i + (it.n or 0)
		end
	end
	return out
end

------------------------------------------------------------------------------
-- HTML artifacts (137): a pasted or opened artifact becomes a page for an
-- ephemeral preview. Network stays off unless the person allows it for that
-- preview; React and JSX need it (their runtime comes from a CDN).

local function esc(s: string): string
	return (string.gsub(s, "[&<>\"]", { ["&"] = "&amp;", ["<"] = "&lt;", [">"] = "&gt;", ['"'] = "&quot;" }))
end
M.escape = esc

function M.csp(network: boolean): string
	if network then
		return "default-src 'self' https: data: blob:; script-src 'unsafe-inline' 'unsafe-eval' https:; style-src 'unsafe-inline' https:; img-src https: data: blob:; font-src https: data:; connect-src https:; base-uri 'none'; form-action 'none'"
	end
	return "default-src 'none'; img-src data: blob:; style-src 'unsafe-inline'; font-src data:; script-src 'unsafe-inline'; media-src data: blob:; base-uri 'none'; form-action 'none'"
end

local function inject_head(html: string, extra: string): string
	local _, j = string.find(html, "<[Hh][Ee][Aa][Dd][^>]*>")
	if j then
		return string.sub(html, 1, j) .. extra .. string.sub(html, j + 1)
	end
	local _, hj = string.find(html, "<[Hh][Tt][Mm][Ll][^>]*>")
	if hj then
		return string.sub(html, 1, hj) .. "<head>" .. extra .. "</head>" .. string.sub(html, hj + 1)
	end
	return "<!DOCTYPE html><html><head>" .. extra .. "</head><body>" .. html .. "</body></html>"
end

local function inline(s: string): string
	s = esc(s)
	s = string.gsub(s, "`([^`]+)`", "<code>%1</code>")
	s = string.gsub(s, "%*%*([^*]+)%*%*", "<strong>%1</strong>")
	s = string.gsub(s, "%*([^*]+)%*", "<em>%1</em>")
	s = string.gsub(s, "%[([^%]]+)%]%((https?://[^%)%s]+)%)", '<a href="%2">%1</a>')
	return s
end

function M.markdown(md: string): string
	local out, para, list, code = {}, {}, nil :: string?, nil :: { string }?
	local function flush()
		if #para > 0 then
			table.insert(out, "<p>" .. inline(table.concat(para, " ")) .. "</p>")
			para = {}
		end
		if list then
			table.insert(out, "</" .. list .. ">")
			list = nil
		end
	end
	for line in string.gmatch(md .. "\n", "([^\n]*)\n") do
		if code then
			if string.match(line, "^```") then
				table.insert(out, "<pre><code>" .. esc(table.concat(code, "\n")) .. "</code></pre>")
				code = nil
			else
				table.insert(code, line)
			end
		elseif string.match(line, "^```") then
			flush()
			code = {}
		elseif string.match(line, "^#+%s") then
			flush()
			local hashes, text = string.match(line, "^(#+)%s+(.*)$")
			local n = math.min(6, #(hashes :: string))
			table.insert(out, `<h{n}>{inline(text :: string)}</h{n}>`)
		elseif string.match(line, "^%s*[-*+]%s+") or string.match(line, "^%s*%d+[.)]%s+") then
			local kind = if string.match(line, "^%s*%d") then "ol" else "ul"
			if #para > 0 then
				table.insert(out, "<p>" .. inline(table.concat(para, " ")) .. "</p>")
				para = {}
			end
			if list ~= kind then
				if list then
					table.insert(out, "</" .. list .. ">")
				end
				table.insert(out, "<" .. kind .. ">")
				list = kind
			end
			table.insert(out, "<li>" .. inline(string.gsub(string.gsub(line, "^%s*[-*+]%s+", ""), "^%s*%d+[.)]%s+", "")) .. "</li>")
		elseif string.match(line, "^%s*$") then
			flush()
		else
			if list then
				table.insert(out, "</" .. list .. ">")
				list = nil
			end
			table.insert(para, line)
		end
	end
	if code then
		table.insert(out, "<pre><code>" .. esc(table.concat(code, "\n")) .. "</code></pre>")
	end
	flush()
	return table.concat(out, "\n")
end

local function kind_of(name: string, text: string): string
	local lower = string.lower(name)
	if string.match(lower, "%.x?html?$") then
		return "html"
	elseif string.match(lower, "%.svg$") then
		return "svg"
	elseif string.match(lower, "%.mdx?$") or string.match(lower, "%.markdown$") then
		return "markdown"
	elseif string.match(lower, "%.[jt]sx$") then
		return "react"
	elseif string.match(lower, "%.mmd$") or string.match(lower, "%.mermaid$") then
		return "mermaid"
	end
	local head = string.lower(string.sub(text, 1, 600))
	if string.find(head, "<!doctype html", 1, true) or string.find(head, "<html", 1, true) then
		return "html"
	elseif string.match(head, "^%s*<svg") or string.match(head, "^%s*<%?xml[^>]*>%s*<svg") then
		return "svg"
	elseif (string.find(text, "from ['\"]react['\"]") or string.find(text, "export default")) and string.find(text, "return%s*%(?%s*<") then
		return "react"
	elseif string.match(head, "^%s*graph%s") or string.match(head, "^%s*flowchart%s") or string.match(head, "^%s*sequencediagram") then
		return "mermaid"
	elseif string.match(head, "^%s*#%s") then
		return "markdown"
	elseif string.find(head, "<body", 1, true) or string.find(head, "<div", 1, true) then
		return "html"
	end
	return "unknown"
end
M.artifact_kind = kind_of

M.ARTIFACT_MAX = 8 * 1024 * 1024

-- { ok, kind, html, network_needed, warnings } for an artifact's text.
function M.artifact(name: string?, text: any, network: boolean?): any
	if type(text) ~= "string" or text == "" then
		return { ok = false, why = "The artifact is empty" }
	end
	if #text > M.ARTIFACT_MAX then
		return { ok = false, why = "Artifacts up to 8 MiB open here" }
	end
	local kind = kind_of(name or "", text)
	local warnings = {}
	local net = network == true
	local meta = `<meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><meta http-equiv="Content-Security-Policy" content="{M.csp(net)}">`
	local html
	if kind == "html" then
		html = inject_head(text, meta)
		if not net and (string.find(text, "src=[\"']https?://") or string.find(text, "href=[\"']https?://[^\"']*%.css")) then
			table.insert(warnings, "Remote files stay blocked until you allow network for this preview")
		end
	elseif kind == "svg" then
		html = "<!DOCTYPE html><html><head>" .. meta .. "<style>html,body{margin:0;height:100%;display:grid;place-items:center;background:#fff}svg{max-width:100%;max-height:100%}</style></head><body>" .. text .. "</body></html>"
	elseif kind == "markdown" then
		html = "<!DOCTYPE html><html><head>" .. meta .. "<style>body{font:15px/1.6 system-ui,sans-serif;max-width:760px;margin:32px auto;padding:0 20px;color:#111}pre{background:#f4f4f5;padding:12px;border-radius:8px;overflow:auto}code{font-family:ui-monospace,monospace}</style></head><body>" .. M.markdown(text) .. "</body></html>"
	elseif kind == "react" then
		if not net then
			return { ok = false, kind = kind, network_needed = true, why = "React artifacts need network for their runtime. Allow network for this preview to open it." }
		end
		local bare = {}
		for spec in string.gmatch(text, "from%s+['\"]([^'\"]+)['\"]") do
			if string.sub(spec, 1, 1) == "@" and string.sub(spec, 1, 2) == "@/" then
				table.insert(warnings, `"{spec}" is a project path the preview cannot resolve`)
			elseif not string.match(spec, "^%.") and not string.match(spec, "^https?:") then
				bare[(string.match(spec, "^(@[^/]+/[^/]+)") or string.match(spec, "^([^/]+)")) :: string] = true
			end
		end
		bare["react"], bare["react-dom"] = true, true
		local names = {}
		for b in bare do
			table.insert(names, b)
		end
		table.sort(names)
		local imports = {}
		for _, b in names do
			table.insert(imports, `"{b}":"https://esm.sh/{if b == "react" or b == "react-dom" then b .. "@18.3.1" else b}?deps=react@18.3.1,react-dom@18.3.1","{b}/":"https://esm.sh/{b}/"`)
		end
		table.insert(imports, '"react-dom/client":"https://esm.sh/react-dom@18.3.1/client?deps=react@18.3.1"')
		local src = string.gsub(text, "</[Ss][Cc][Rr][Ii][Pp][Tt]", "<\\/script")
		local default_name = string.match(text, "export%s+default%s+function%s+([%w_]+)")
			or string.match(text, "export%s+default%s+class%s+([%w_]+)")
			or string.match(text, "export%s+default%s+([%a_][%w_]*)%s*;?%s*$")
			or string.match(text, "export%s+default%s+([%a_][%w_]*)%s*;?%s*\n")
		local mount = ""
		if default_name then
			mount = `__dlRoot(document.getElementById("root")).render(__dlReact.createElement({default_name}));\n`
		else
			table.insert(warnings, "No default export found to mount")
		end
		html = "<!DOCTYPE html><html><head>" .. meta
			.. '<script type="importmap">{"imports":{' .. table.concat(imports, ",") .. "}}</script>"
			.. '<script src="https://unpkg.com/@babel/standalone@7.26.4/babel.min.js" crossorigin="anonymous"></script>'
			.. '<style>html,body,#root{margin:0;min-height:100%}</style></head><body><div id="root"></div>'
			.. '<script type="text/babel" data-type="module" data-presets="react,typescript" data-filename="artifact.tsx">\n'
			.. src
			.. "\nimport { createRoot as __dlRoot } from 'react-dom/client';\nimport * as __dlReact from 'react';\n"
			.. mount
			.. "</script></body></html>"
	elseif kind == "mermaid" then
		return { ok = false, kind = kind, why = "Mermaid diagrams need a renderer this preview does not include. Export them as SVG first." }
	else
		html = "<!DOCTYPE html><html><head>" .. meta .. "<style>body{font:13px/1.5 ui-monospace,monospace;margin:20px;white-space:pre-wrap}</style></head><body>" .. esc(text) .. "</body></html>"
		table.insert(warnings, "Shown as text: the file type is not recognised")
	end
	return { ok = true, kind = kind, html = html, network = net, warnings = warnings }
end

return M
