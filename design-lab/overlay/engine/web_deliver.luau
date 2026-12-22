--!nonstrict
-- HTML delivery (lane 23, audit 148-149): what an exported page needs
-- beyond engine/export.luau's markup. Pure string work, used by the
-- service extension (engine/ext/p23_slides.luau) and its tests.
--
--   assets   "embed"    pictures as data: URLs (one self-contained file)
--            "relative" files under assets/ beside index.html (ZIP or folder)
--            "absolute" file:/// URLs of those files (folder only)
--            "keep"     the Design's own references untouched
--   center   the exported frames centred in the window
--   tailwind utility classes plus their own generated CSS, so the page
--            works offline and with a Tailwind build alike
-- A reference that has no stored picture is kept as it was and reported.
local M = {}

M.ASSETS = { embed = true, relative = true, absolute = true, keep = true }
M.EXT = { ["image/png"] = "png", ["image/jpeg"] = "jpg", ["image/webp"] = "webp", ["image/gif"] = "gif", ["image/svg+xml"] = "svg" }
M.WRAP = '  <div style="display: flex; flex-direction: column; gap: 48px; padding: 48px; align-items: flex-start">'
M.WRAP_CENTER = '  <div style="display: flex; flex-direction: column; gap: 48px; padding: 48px; align-items: center; justify-content: center; min-height: 100vh; box-sizing: border-box">'
M.ASSET_DIR = "assets"

-- Inline pictures past this many characters (lane 11's mesh PNGs) go beside
-- the page too when pictures are files.
M.INLINE_MAX = 16 * 1024

-- A data: picture's (mime, base64), or nil.
function M.data_picture(url: string): (string?, string?)
	local mime, b64 = string.match(url, "^data:(image/[%w%+%.%-]+);base64,([%w%+/=]+)$")
	if mime and M.EXT[mime] then
		return mime, b64
	end
	return nil, nil
end

-- A short stable name for text (FNV-1a, 32 bits, hex).
function M.short_hash(s: string): string
	local h = 2166136261
	for i = 1, #s do
		h = bit32.bxor(h, string.byte(s, i))
		h = (h * 16777619) % 4294967296
	end
	return string.format("%08x", h)
end

-- (a url written inside an HTML attribute, lane 12's picture layers:
-- `style="background:url(&quot;X&quot;)"`, X quoted then HTML-escaped)
local ATTR = "url%(&quot;(.-)&quot;%)"
local function attr_unescape(s: string): string
	s = string.gsub(s, "&lt;", "<")
	s = string.gsub(s, "&gt;", ">")
	s = string.gsub(s, "&#39;", "'")
	s = string.gsub(s, "&quot;", '"')
	return (string.gsub(s, "&amp;", "&"))
end
local function attr_escape(s: string): string
	s = string.gsub(s, "&", "&amp;")
	s = string.gsub(s, '"', "&quot;")
	s = string.gsub(s, "<", "&lt;")
	return (string.gsub(s, ">", "&gt;"))
end

-- The quoted url(...) references, unique, in order of appearance (CSS
-- first, then those inside attributes).
function M.urls(html: string): { string }
	local out, seen = {}, {}
	local function add(u: string)
		if u ~= "" and not seen[u] then
			seen[u] = true
			table.insert(out, u)
		end
	end
	for raw in string.gmatch(html, 'url%("(.-[^\\])"%)') do
		add((string.gsub(raw, "\\(.)", "%1")))
	end
	for raw in string.gmatch(html, ATTR) do
		add((string.gsub(attr_unescape(raw), "\\(.)", "%1")))
	end
	return out
end

local function quote(s: string): string
	return '"' .. string.gsub(s, '["\\]', "\\%0") .. '"'
end

-- Each url("X") with map[X] replaced (inside attributes too, escaped for
-- them); others left exactly as they were.
function M.rewrite(html: string, map: { [string]: string }): string
	html = string.gsub(html, 'url%("(.-[^\\])"%)', function(raw: string): string?
		local u = string.gsub(raw, "\\(.)", "%1")
		local to = map[u]
		if to then
			return "url(" .. quote(to) .. ")"
		end
		return nil
	end)
	return (string.gsub(html, ATTR, function(raw: string): string?
		local u = string.gsub(attr_unescape(raw), "\\(.)", "%1")
		local to = map[u]
		if to then
			return "url(" .. attr_escape(quote(to)) .. ")"
		end
		return nil
	end))
end

-- Whether a reference already stands on its own (data:, blob:) or is remote.
function M.kind(url: string): string
	local l = string.lower(url)
	if string.sub(l, 1, 5) == "data:" or string.sub(l, 1, 5) == "blob:" then
		return "inline"
	elseif string.sub(l, 1, 7) == "http://" or string.sub(l, 1, 8) == "https://" or string.sub(l, 1, 2) == "//" then
		return "remote"
	end
	return "local"
end

-- A file name for a stored picture: assets/<key>.<ext>, unique per key.
function M.asset_path(key: string, mime: string?): string
	local safe = string.gsub(key, "[^%w%-_]", "_")
	return `{M.ASSET_DIR}/{safe}.{M.EXT[mime or ""] or "bin"}`
end

-- The page's Content-Security-Policy allowing pictures beside it.
function M.allow_files(html: string): string
	local out = string.gsub(html, "img%-src data: blob:;", "img-src 'self' file: data: blob:;", 1)
	return out
end

-- A file:/// URL for an absolute path (forward slashes, spaces and the
-- like percent-encoded).
function M.file_url(path: string): string
	local p = string.gsub(path, "\\", "/")
	if not string.find(p, "^/") then
		p = "/" .. p
	end
	p = string.gsub(p, "[^%w%-%._~/:]", function(c: string): string
		return string.format("%%%02X", string.byte(c))
	end)
	return "file://" .. p
end

-- The folder part of a path.
function M.dirname(path: string): string
	local d = string.match(path, "^(.*)[/\\][^/\\]*$")
	return d or "."
end

-- A folder name safe for zeron.write_file (no ".."). Absolute paths are
-- kept only for the person's own export; relative_only (agent tools)
-- refuses them so writes stay under the caller's export folder.
function M.clean_folder(name: string?, relative_only: boolean?): (string?, string?)
	if type(name) ~= "string" then
		return nil, "Choose a folder name"
	end
	local s = string.gsub(name, "^%s+", "")
	s = string.gsub(s, "%s+$", "")
	if s == "" then
		return nil, "Choose a folder name"
	end
	if string.find(s, "%.%.") then
		return nil, "A folder name can't go up a level"
	end
	local absolute = string.find(s, "^[/\\~]") ~= nil or string.find(s, "^%a:[/\\]") ~= nil
	if absolute and relative_only then
		return nil, "Use a folder name inside the export folder"
	end
	if not absolute then
		s = string.gsub(s, '[<>:"|%?%*]', "_")
	end
	s = string.gsub(s, "[/\\]+$", "")
	if #s > 240 then
		return nil, "That folder name is too long"
	end
	return s, nil
end

-- A CSS class selector for a utility class token (every character that
-- isn't a letter, digit, - or _ escaped; a leading digit escaped as code).
function M.class_selector(token: string): string
	local out = string.gsub(token, "[^%w%-_]", "\\%0")
	if string.find(out, "^%d") then
		out = string.format("\\%x ", string.byte(out)) .. string.sub(out, 2)
	end
	return "." .. out
end

-- The CSS for utility classes: { [token] = { prop, value } } sorted by token.
function M.utility_css(rules: { [string]: any }): string
	local tokens = {}
	for t in rules do
		table.insert(tokens, t)
	end
	table.sort(tokens)
	local out = {}
	for _, t in tokens do
		local d = rules[t]
		if type(d) == "table" and type(d[1]) == "string" and type(d[2]) == "string" then
			table.insert(out, `{M.class_selector(t)} \{ {d[1]}: {d[2]}; }`)
		end
	end
	if #out == 0 then
		return ""
	end
	return "/* Utility classes (Tailwind names, generated CSS) */\n" .. table.concat(out, "\n") .. "\n"
end

-- Tailwind's arbitrary value encoding back to CSS ("_" is a space, "\\_" an underscore).
function M.unarbitrary(v: string): string
	local out = string.gsub(v, "\\_", "\1")
	out = string.gsub(out, "_", " ")
	return (string.gsub(out, "\1", "_"))
end

local STATE = {
	hover = { pseudo = "hover", group = false },
	["group-hover"] = { pseudo = "hover", group = true },
	active = { pseudo = "active", group = false },
	["group-active"] = { pseudo = "active", group = true },
}

-- CSS for the export's state and transition classes (hover:[k:v],
-- group-hover:[&_path]:[k:v], active:…, [transition:…], origin-center), so a
-- full Tailwind page hovers and presses without Tailwind. Hover rules sit
-- in @media (hover: hover) as in CSS mode; press rules follow them.
function M.variant_css(tokens: { [string]: any }): string
	local list = {}
	for t in tokens do
		table.insert(list, t)
	end
	table.sort(list)
	local base, hover, active = {}, {}, {}
	for _, t in list do
		local sel = M.class_selector(t)
		if t == "origin-center" then
			table.insert(base, `{sel} \{ transform-origin: center; }`)
		else
			local variant, rest = string.match(t, "^([%w%-]+):(.+)$")
			local state = if variant then STATE[variant] else nil
			if variant and not state then
				rest = nil
			elseif not variant then
				rest = t
			end
			local sub = ""
			if rest and string.sub(rest, 1, 9) == "[&_path]:" then
				sub = " path"
				rest = string.sub(rest, 10)
			end
			local k, v = nil, nil
			if rest then
				k, v = string.match(rest, "^%[([%a%-]+):(.+)%]$")
			end
			if k and v then
				local decl = `{k}: {M.unarbitrary(v)};`
				if not state then
					table.insert(base, `{sel}{sub} \{ {decl} }`)
				else
					local s = if state.group then `.group:{state.pseudo} {sel}{sub}` else `{sel}:{state.pseudo}{sub}`
					table.insert(if state.pseudo == "hover" then hover else active, `{s} \{ {decl} }`)
				end
			end
		end
	end
	local out = {}
	for _, r in base do
		table.insert(out, r)
	end
	if #hover > 0 then
		table.insert(out, "@media (hover: hover) {\n  " .. table.concat(hover, "\n  ") .. "\n}")
	end
	for _, r in active do
		table.insert(out, r)
	end
	if #out == 0 then
		return ""
	end
	return "/* Hover, press and transitions (Tailwind names, generated CSS) */\n" .. table.concat(out, "\n") .. "\n"
end

-- Font families a document's text uses, sorted.
function M.families(doc: any): { string }
	local seen, out = {}, {}
	local function walk(n: any)
		if type(n) ~= "table" then
			return
		end
		if type(n.fontFamily) == "string" and n.fontFamily ~= "" and not seen[n.fontFamily] then
			seen[n.fontFamily] = true
			table.insert(out, n.fontFamily)
		end
		if type(n.children) == "table" then
			for _, c in n.children do
				walk(c)
			end
		end
	end
	walk({ children = doc and doc.children })
	table.sort(out)
	return out
end

M.SYSTEM_FONTS = {
	Georgia = true, Arial = true, ["Segoe UI"] = true, ["Times New Roman"] = true, ["Courier New"] = true,
	Verdana = true, Tahoma = true, Impact = true, Helvetica = true, ["system-ui"] = true, ["sans-serif"] = true,
	serif = true, monospace = true,
}

-- Reads delivery options leniently into a clean table.
function M.options(args: any): any
	local a = if type(args) == "table" then args else {}
	local o = {
		css = if a.css == "css" then "css" else "tailwind",
		assets = if M.ASSETS[a.assets] then a.assets else "embed",
		center = a.center == true,
		names = a.names == true,
		ids = a.ids == true,
		target = if a.target == "zip" or a.target == "folder" then a.target else "file",
		motion = a.motion ~= false,
		trigger = if a.trigger == "view" then "view" else "load",
		stagger = if type(a.stagger) == "number" and a.stagger == a.stagger then math.clamp(math.floor(a.stagger), 0, 2000) else 0,
		responsive = a.responsive == true,
		fonts = a.fonts ~= false,
	}
	-- A single file can't carry files beside it; absolute paths need a folder.
	if o.target == "file" and o.assets == "relative" then
		o.assets = "embed"
		o.coerced = "A single file embeds its pictures"
	elseif o.target ~= "folder" and o.assets == "absolute" then
		o.assets = if o.target == "zip" then "relative" else "embed"
		o.coerced = "Absolute paths need a folder export"
	end
	return o
end

-- Lane 15 shaders inside the exported frames (reports/shader15.md): HTML
-- can't run GLSL, so fills and effects use their stored still
-- (`lab:custom/<key>.<picture>-<sig>`, older ones without `-<sig>`).
-- Counted so the preflight says so.
M.SHADER_STILL = "^lab:custom/%x+%.([%w_%-]+)$"

-- The stored picture's key in a still url: "<picture>" without its signature.
function M.still_picture(url: string): string?
	local pic = string.match(url, "^lab:custom/%x+%.([%w_]+)%-%x+$")
	return pic or string.match(url, M.SHADER_STILL)
end

local function items(v: any): { any }
	if type(v) ~= "table" then
		return {}
	end
	if v.type ~= nil then
		return { v }
	end
	return v
end

function M.shaders(doc: any, ids: { string }): { effects: number, fills: number, stills: number }
	local want = {}
	for _, id in ids do
		want[id] = true
	end
	local out = { effects = 0, fills = 0, stills = 0 }
	local function walk(n: any, inside: boolean)
		if type(n) ~= "table" then
			return
		end
		inside = inside or want[n.id] == true
		if inside and n.enabled ~= false then
			for _, e in items(n.effect) do
				if type(e) == "table" and e.type == "shader" and e.enabled ~= false then
					out.effects += 1
				end
			end
			for _, f in items(n.fill) do
				local url = if type(f) == "table" then f.url else nil
				if type(url) == "string" and string.find(url, "^lab:custom/") then
					if string.match(url, M.SHADER_STILL) then
						out.stills += 1
					else
						out.fills += 1
					end
				end
			end
		end
		if n.enabled == false then
			return
		end
		for _, c in items(n.children) do
			walk(c, inside)
		end
	end
	walk({ children = doc.children }, false)
	return out
end

return M
