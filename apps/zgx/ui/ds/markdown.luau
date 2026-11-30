local control = require("@self/control")
local token = require("@self/token")
local Icon = require("@self/icon")
local Lightbox = require("@self/lightbox")
local ReplyPicture = require("@self/reply_picture")
local Checkbox = require("@self/checkbox")
local ToggleButton = require("@self/toggle_button")
local Syntax = require("@self/syntax")
local Motion = require("@self/motion")
local Links = require("@ds/links")
-- (Where the pointer was over a link: a menu a click opens goes there.)
local MenuAt = require("@ds/menu_at")
local Rail = require("@self/rail")
local FileIcon = require("@self/file_icons")
local Math = require("@self/math")
local Mermaid = require("@self/mermaid")
local MarkdownFind = require("@self/markdown_find")
local ChatChipLook = require("@self/chat_chip_look")
local AttachmentMentions = require("@self/attachment_mentions")
local locale = require("@self/locale")
local look = require("@self/look")

export type LinkEntry = Links.Entry
export type LinkMenu = Links.Menu
-- What a text's inline code is drawn as links by (Props' `code`).
export type Code = {
	links: (texts: { string }) -> any,
	epoch: (() -> string)?,
	open: ((target: string, mods: Links.Mods?) -> ())?,
	menu: ((target: string) -> Links.Menu?)?,
}
-- What a link is drawn as instead of a link (Props' `link_chip`).
export type LinkChip = { file: boolean?, skill: string?, chat: { title: string?, unresolved: boolean? }? }
export type Props = {
	veil: boolean?,
	veil_seed: boolean?,
	text: string | () -> string,
	key: string?,
	breaks: boolean?,
	track: ((block: Ref) -> () -> ())?,
	image: ((src: string) -> string?)?,
	image_size: ((src: string) -> (number?, number?))?,
	-- what opens it, or nil to leave it styled only. `mods` are the keys
	-- the click held, when any that mean something (ds/links `Mods`: ⌘, or a
	-- middle click; ⌥), else nil. `source`: what the target was written as,
	-- when it isn't a link's own: "code" for inline code a page that has no
	-- `code` (a document's preview) takes for a path, else nil.
	open: ((target: string, mods: Links.Mods?, source: string?) -> ())?,
	-- The chat whose panel a web link belongs to (a lane's, a split pane's:
	-- screens/chat/links `panel_of`), a string or a function giving it as the
	-- page may change it: handed to the app's opener (ds/links `opener`), which
	-- opens the browser tab there instead of beside the chat on show. Nil:
	-- the app's own pick (the chat on show).
	owner: (string | () -> string?)?,
	link_menu: ((target: string) -> Links.Menu?)?,
	-- skills (`skill`, its name: the chip a picked skill is), or another
	-- chat (`chat`: the chip says its `title` as it is now in place of the
	-- words the link was written with, and is dim, its icon struck, when
	-- the chat is `unresolved`: not there any more). Nil: a link.
	-- (`label`: what the link says, in whole: words that aren't the file's
	-- path leave it a link, not a file's chip.)
	link_chip: ((target: string, label: string?) -> LinkChip?)?,
	-- Inline code that may be a path, drawn as a link only once the page
	-- has found what it names (screens/chat/links `code`): `links(texts)` a
	-- promise (`:after(on_answers, on_error)`) of `{ [text] = Resolution }`
	-- (its `kind` says: a file, a folder, a chat… is a link; `missing` and
	-- `not_link` are code), asked once for the code of what is built, a
	-- frame after it is, and only once `settled` says the text is done being
	-- written; `epoch()` a word that changes when what it said may be out of
	-- date (the folder changed: asked again, the old answer drawn meanwhile);
	-- `open(target)` and `menu(target)` a click's and a context menu's for
	-- it, as `open` and `link_menu` are for a link's. Until it answers, code
	-- is code. Without `code`, code that reads as a file's path is a link
	-- (as a plugin's text has always been).
	code: Code?,
	-- Whether the text is done being written (a reply's turn is over): what
	-- `code` waits for. Without it, a text is.
	settled: (() -> boolean)?,
	-- The target a click is waiting for the host to resolve ("" when none):
	-- the paragraph holding that link shows a busy cursor meanwhile.
	busy: (() -> string)?,
	-- A link's tooltip text: a promise (`:after(on_text, on_error)`) of one
	-- or more lines, the first what the link names (a web link's host, for
	-- bold), the next a quieter word (screens/chat/links `link_tip`; `label`:
	-- the words the link is written with). NOT DRAWN YET: the pinned zgx's
	-- `ui.span` has no tooltip or hover event to hang it on, so nothing here
	-- reads it; it is declared for the zgx that has them. Where a web link
	-- shows its destination meanwhile: the heading of its context menu
	-- (ds/links `web_items`, given the words it is written with).
	link_tip: ((target: string, label: string?) -> any)?,
	attached: { [string]: { kind: string, icon: string? } }?,
	task: ((k: number, done: boolean) -> ())?,
	window: { key: string, view: Ref, offset: State<number>, live: (() -> boolean)?, at_end: State<boolean>?, row: Ref? }?,
	pictures: ReplyPicture.Pictures?,
	group: string?,
	find: Find?,
	small: boolean?,
	ink: string?,
}
export type FindAt = { key: string, block: number, k: number }
export type Find = {
	key: string,
	query: () -> string,
	current: () -> FindAt?,
	reveal: ((block: Ref) -> ())?,
}

local VEIL_MIN, VEIL_MAX, VEIL_EMA_SEED, VEIL_GAP_MAX = 120, 400, 160, 1000
local VEIL_SETTLE = 50
type VeilChunk = { from: number, to: number, started: number, ms: number, boost: number }
type VeilElem = { text: string, chunks: { VeilChunk }, ema: number, last: number? }
type Veil = {
	elems: { [string]: VeilElem },
	seeding: boolean,
	tick: State<number>?,
	ticking: any,
	clocks: number?,
	ends: number?,
}
local VEIL_MOST = 400
local veils_now: { [string]: Veil } = {}
local veils_old: { [string]: Veil } = {}
local veil_count = 0
local function veil_of(key: string, seeding: boolean): Veil
	local v = veils_now[key]
	if v then
		return v
	end
	v = veils_old[key]
	if not v then
		v = { elems = {}, seeding = seeding, ticking = nil } :: any
	end
	if veil_count >= VEIL_MOST then
		veils_now, veils_old, veil_count = {}, veils_now, 0
	end
	veil_count += 1
	veils_now[key] = v
	return v
end
local function veil_tick(v: Veil)
	local tick = v.tick
	if not tick then
		return
	end
	if v.ticking then
		v.ticking:cancel()
	end
	local clock = (v.clocks or 0) + 1
	v.clocks = clock
	v.ticking = anime.animate(tick, {
		value = tick:peek() + 1,
		duration = math.max((v.ends or 0) - ui.now(), 0) + VEIL_SETTLE,
		ease = "linear",
		onComplete = function()
			if v.clocks ~= clock then
				return
			end
			v.ticking = nil
			if ui.now() < (v.ends or 0) then
				veil_tick(v)
			end
		end,
	})
end
local function utf8_floor(s: string, k: number): number
	local len = #s
	if k <= 0 then
		return 0
	end
	if k >= len then
		return len
	end
	while k > 0 and bit32.band(string.byte(s, k + 1), 0xC0) == 0x80 do
		k -= 1
	end
	return k
end
local function utf8_ceil(s: string, k: number): number
	local len = #s
	if k <= 0 then
		return 0
	end
	if k >= len then
		return len
	end
	while k < len and bit32.band(string.byte(s, k + 1), 0xC0) == 0x80 do
		k += 1
	end
	return k
end
local function is_md_syntax(b: number): boolean
	return b == 42 or b == 95 or b == 126 or b == 96 or b == 91 or b == 93 or b == 92
end
local function syntax_covered(old: string, new: string, p: number): number?
	local i, j = p + 1, p + 1
	local olen, nlen = #old, #new
	while i <= olen and j <= nlen do
		if string.byte(old, i) == string.byte(new, j) then
			i += 1
			j += 1
		else
			local skipped = 0
			while skipped < 4 and j + skipped <= nlen and is_md_syntax(string.byte(new, j + skipped)) do
				skipped += 1
			end
			if skipped > 0 and (j + skipped > nlen or string.byte(old, i) == string.byte(new, j + skipped)) then
				j += skipped
			else
				local removed = 0
				while removed < 4 and i + removed <= olen and is_md_syntax(string.byte(old, i + removed)) do
					removed += 1
				end
				if removed > 0 and (i + removed > olen or string.byte(old, i + removed) == string.byte(new, j)) then
					i += removed
				else
					return nil
				end
			end
		end
	end
	while i <= olen and is_md_syntax(string.byte(old, i)) do
		i += 1
	end
	if i <= olen then
		return nil
	end
	return utf8_floor(new, j - 1)
end
local function veil_chunks(v: Veil, id: string, text: string, seed: boolean?): { VeilChunk }
	local e = v.elems[id]
	if not e then
		e = { text = if v.seeding or seed then text else "", chunks = {}, ema = VEIL_EMA_SEED, last = nil } :: any
		v.elems[id] = e
	end
	local now = ui.now()
	if text ~= e.text then
		local p = 0
		local most = math.min(#text, #e.text)
		while p < most and string.byte(text, p + 1) == string.byte(e.text, p + 1) do
			p += 1
		end
		p = utf8_floor(text, p)
		local covered = p
		local shifted = false
		if p < #e.text then
			local repaired = syntax_covered(e.text, text, p)
			if repaired then
				covered = utf8_floor(text, repaired)
				shifted = true
			end
		end
		local kept: { VeilChunk } = {}
		local prev_to = 0
		if shifted then
			local delta = covered - #e.text
			for _, c in e.chunks do
				if c.to <= p then
					c.from = math.max(utf8_floor(text, c.from), prev_to)
					c.to = utf8_floor(text, c.to)
				elseif c.from < p then
					c.from = math.max(utf8_floor(text, c.from), prev_to)
					c.to = utf8_floor(text, math.clamp(c.to + delta, p, covered))
				else
					c.from = math.max(utf8_floor(text, math.clamp(c.from + delta, p, covered)), prev_to)
					c.to = utf8_floor(text, math.clamp(c.to + delta, p, covered))
				end
				if c.from < c.to then
					prev_to = c.to
					table.insert(kept, c)
				end
			end
		else
			for _, c in e.chunks do
				if c.from < p then
					c.from = math.max(utf8_floor(text, c.from), prev_to)
					c.to = utf8_floor(text, math.min(c.to, p))
					if c.from < c.to then
						prev_to = c.to
						table.insert(kept, c)
					end
				end
			end
		end
		e.chunks = kept
		if #text > covered then
			if e.last then
				e.ema = e.ema * 0.7 + math.min(now - e.last, VEIL_GAP_MAX) * 0.3
			end
			e.last = now
			table.insert(e.chunks, { from = covered, to = #text, started = now, ms = math.clamp(e.ema * 3, VEIL_MIN, VEIL_MAX), boost = 1 })
		end
		e.text = text
	end
	local going: { VeilChunk } = {}
	for _, c in e.chunks do
		if (now - c.started) * c.boost < c.ms then
			table.insert(going, c)
		end
	end
	e.chunks = going
	local boost = 1 + 0.3 * math.max(#going - 2, 0)
	local longest = 0
	for _, c in going do
		if boost > c.boost then
			c.boost = boost
		end
		local left = c.ms / c.boost - (now - c.started)
		if left > longest then
			longest = left
		end
	end
	if v.tick and longest > 0 then
		v.ends = math.max(v.ends or 0, now + longest)
		veil_tick(v)
	end
	return going
end
local accented_ink = look.accented_ink

local function veil_color(v: Veil, color: any, c: VeilChunk): any
	local shown = if type(color) == "function" then color() else color
	local plain = if type(shown) == "string" and string.sub(shown, 1, 1) == "$" then ui.theme.get(string.sub(shown, 2)) else shown
	local r, g, b, a = string.match(tostring(plain), "^#(%x%x)(%x%x)(%x%x)(%x?%x?)$")
	if not r then
		return color
	end
	local most = if a ~= "" then (tonumber(a, 16) :: number) / 255 else 1
	return function(): any
		local p = (ui.now() - c.started) * c.boost / c.ms
		if p >= 1 then
			return if type(color) == "function" then color() else color
		end
		if v.tick then
			v.tick:get()
		end
		local alpha = most * (1 - (1 - math.max(p, 0)) ^ 1.6)
		return string.format("#%s%s%s%02x", r :: string, g :: string, b :: string, math.floor(alpha * 255 + 0.5))
	end
end
local function veil_pieces(fading: { VeilChunk }, from: number, to: number, piece: (s: number, e: number, c: VeilChunk?) -> ())
	local at = from
	for _, c in fading do
		local s, e = math.max(c.from + 1, at), math.min(c.to, to)
		if s <= e then
			if s > at then
				piece(at, s - 1, nil)
			end
			piece(s, e, c)
			at = e + 1
		end
	end
	if at <= to then
		piece(at, to, nil)
	end
end

-- A text's inline code the host is asked about (Props' `code`): which words
-- it said are links (`found`: a state, so a paragraph builds again as it
-- answers), which were asked (`asked`, per `epoch`), and those waiting for
-- the frame's one call (`queue`).
type Codes = {
	links: (texts: { string }) -> any,
	epoch: (() -> string)?,
	open: ((target: string, mods: Links.Mods?) -> ())?,
	menu: ((target: string) -> Links.Menu?)?,
	settled: (() -> boolean)?,
	found: State<{ [string]: boolean }>,
	asked: { [string]: boolean },
	queue: { string },
	queued: boolean,
	epoch_seen: string,
}

type Ctx = {
	veil: Veil?,
	veil_seed: boolean?,
	image: ((src: string) -> string?)?,
	image_size: ((src: string) -> (number?, number?))?,
	open: ((target: string, mods: Links.Mods?, source: string?) -> ())?,
	owner: (string | () -> string?)?,
	link_menu: ((target: string) -> Links.Menu?)?,
	link_chip: ((target: string, label: string?) -> LinkChip?)?,
	codes: Codes?,
	busy: (() -> string)?,
	attached: { [string]: { kind: string, icon: string? } }?,
	task: ((k: number, done: boolean) -> ())?,
	tasks: { [any]: number },
	pictures: ReplyPicture.Pictures?,
	group: string?,
	find: { q: string, cur: number, n: number }?,
	small: boolean?,
	source: (() -> string)?,
}

local orders: { [string]: { ReplyPicture.Entry } } = {}

local function enlist(group: string, b: { src: string, alt: string })
	local order = orders[group] or {}
	orders[group] = order
	for _, e in order do
		if e.src == b.src then
			return
		end
	end
	table.insert(order, { src = b.src, alt = b.alt })
end

local function parse(text: string, opts: MarkdownOptions): { MarkdownBlock }
	return MarkdownFind.parse(text, opts)
end

local OPEN_BOX, DONE_BOX = "☐ ", "☑ "

local function task_of(item: { MarkdownBlock }): boolean?
	local first = item[1]
	if not first or first.t ~= "p" or not first.s[1] then
		return nil
	end
	local x = first.s[1].x
	if string.sub(x, 1, #OPEN_BOX) == OPEN_BOX then
		return false
	elseif string.sub(x, 1, #DONE_BOX) == DONE_BOX then
		return true
	end
	return nil
end

local function without_box(item: { MarkdownBlock }): { MarkdownBlock }
	local first = item[1] :: any
	local runs_ = table.clone(first.s)
	local head = table.clone(runs_[1])
	head.x = string.sub(head.x, #OPEN_BOX + 1)
	if head.x == "" then
		table.remove(runs_, 1)
	else
		runs_[1] = head
	end
	local p = table.clone(first)
	p.s = runs_
	local out = table.clone(item)
	out[1] = p
	return out
end

local function number_tasks(list: { MarkdownBlock }, into: { [any]: number })
	local n = 0
	local function walk(bs: { MarkdownBlock })
		for _, b in bs do
			if b.t == "ul" or b.t == "ol" then
				for _, item in b.items do
					if task_of(item) ~= nil then
						n += 1
						into[item] = n
					end
					walk(item)
				end
			elseif b.t == "quote" then
				walk(b.b)
			end
		end
	end
	walk(list)
end


local SIZE = "$zeron.prose.size"
local LINE = "$zeron.prose.line"
local SMALL_SIZE = "$zeron.prose.small.size"
local SMALL_LINE = "$zeron.prose.small.line"

local function size_of(ctx: Ctx?): (string, string)
	if ctx and ctx.small then
		return SMALL_SIZE, SMALL_LINE
	end
	return SIZE, LINE
end

-- styled as one. (An address that isn't sound is no link: ds/links `inert`.)
local function opens(a: string): boolean
	return Links.web(a)
end

-- The chat whose panel a web link belongs to, as the page says now.
local function owner_of(ctx: Ctx?): string?
	local owner = if ctx then ctx.owner else nil
	if type(owner) == "function" then
		return (owner :: () -> string?)()
	end
	return owner :: string?
end

-- Whether inline code reads as a file's path (`src/app.rs`, `./a/b.ts:12`,
-- `/Users/me/x.md#L3-L9`, `Cargo.toml`): no spaces, a file name with an
-- extension, and either a folder before it or an extension files have
-- (so `self.state` or `os.path` stay code). An optional line (`:12`,
-- `:12:5`, `:12-20`, `#L12`) may follow, as ds/screens/chat/file_links
-- resolves.
local CODE_PATH_EXT = {}
for ext in string.gmatch(
	"rs luau lua ts tsx js jsx mjs cjs mts cts json jsonc toml yaml yml md mdx txt py rb go java kt kts swift m mm c cc cpp cxx h hh hpp cs fs php sh bash zsh fish ps1 sql html htm css scss sass less vue svelte astro xml plist gradle proto graphql gql lock env ini cfg conf csv tsv ipynb dart ex exs erl hs ml scala clj zig nim sol tf hcl nix dockerfile makefile cmake bzl wgsl glsl hlsl metal svg png jpg jpeg gif webp pdf",
	"%S+"
) do
	CODE_PATH_EXT[ext] = true
end
local function code_path(text: string): boolean
	if #text < 3 or #text > 400 or string.find(text, "%s") or string.find(text, "://", 1, true) then
		return false
	end
	-- (Its line, if any, set aside.)
	local path = string.gsub(text, "#L%d+.*$", "")
	path = string.gsub(path, ":%d+[%-:]?%d*$", "")
	if not string.match(path, "^[%w%._%-/~@+]+$") or string.find(path, "//", 1, true) then
		return false
	end
	local name = string.match(path, "([^/]+)$")
	if not name then
		return false
	end
	local ext = string.match(name, "^.+%.([%w]+)$")
	if not ext or string.match(name, "^%.+$") then
		return false
	end
	ext = string.lower(ext)
	local folder = string.find(path, "/", 1, true) ~= nil
	if folder then
		-- (A module path written with dots, `a.b/c`, is still a path; a
		-- version or a number, `1.2/3.4`, isn't.)
		return not string.match(ext, "^%d+$")
	end
	return CODE_PATH_EXT[ext] == true
end

local CHIP_PADDING = { 2, 7, 2 }
local CHIP_PADDING_TIGHT = { 2, 7, 3 }
local CHIP_RADIUS = ui.raw(5, "Zeron's inline chip corner (chip.rs)")
local function chip_padding(span: { [any]: any }): { number }
	return if span.text_size ~= nil then CHIP_PADDING_TIGHT else CHIP_PADDING
end
local function chip_icon(icon: { [string]: any }): { [string]: any }
	icon.size = 13
	icon.gap = 2
	icon.bg = "$zeron.chip.well"
	icon.radius = 3
	icon.pad = 2
	return icon
end

local function mention_chip(span: { [any]: any }, target: string, name: string, shown: LinkChip?)
	local chat = string.match(target, "^zeron%-chat:") ~= nil or string.match(target, "^zeron://open/chat/") ~= nil
	-- (A chat's chip says its title as it is now, if the page knows it.)
	local about = if chat and shown then shown.chat else nil
	if about and about.title then
		name = about.title
	end
	local dir = string.sub(target, -1) == "/"
	local file = string.match(string.match(target, "^[^#]*") or target, "([^/]+)/?$") or name
	file = string.match(file, "^(.-):%d") or file
	span.color = nil
	local set = if string.find(ui.theme.kind(), "dark", 1, true) then "dark" else "light"
	span.underline = false
	span.underline_offset = nil
	span.hover = {}
	span.bg = "$zeron.chip.bg"
	span[1] = name
	span.padding = chip_padding(span)
	span.radius = CHIP_RADIUS
	if chat then
		-- (Dim, its glyph struck through, for a chat that isn't there any more.)
		local look = ChatChipLook(about)
		span.color = look.color
		span.icon = chip_icon { src = look.icon, tint = look.tint }
		return
	end
	span.icon = chip_icon { src = `assets/icons/files/{set}/{FileIcon.of(if string.find(file, ".", 1, true) or dir then file else name, dir)}.svg` }
end

local ATTACHED = "%(attachment: ([^%)\n]+)%)"
local function attached_runs(list: { MarkdownRun }, ctx: Ctx?): { MarkdownRun }
	local carried = if ctx then ctx.attached else nil
	if not carried then
		return list
	end
	local out: { MarkdownRun }? = nil
	for i, r in list do
		local pieces: { MarkdownRun }? = nil
		if not r.a and not r.c and not r.img and type(r.x) == "string" and string.find(r.x, "(attachment: ", 1, true) then
			local at, copied = 1, 1
			while true do
				local s, e, name = string.find(r.x, ATTACHED, at)
				if not s or not e then
					break
				end
				if carried[name] then
					pieces = pieces or {}
					if s > copied then
						local before = table.clone(r)
						before.x = string.sub(r.x, copied, s - 1)
						table.insert(pieces :: any, before)
					end
					local chip = table.clone(r) :: any
					chip.x = string.sub(r.x, s, e)
					chip.attached = name
					table.insert(pieces :: any, chip)
					copied = e + 1
				end
				at = e + 1
			end
			if pieces and copied <= #r.x then
				local rest = table.clone(r)
				rest.x = string.sub(r.x, copied)
				table.insert(pieces :: any, rest)
			end
		end
		if pieces and not out then
			out = table.move(list, 1, i - 1, 1, {})
		end
		if out then
			for _, p in pieces or { r } do
				table.insert(out :: any, p)
			end
		end
	end
	return out or list
end

local function attachment_chip(span: { [any]: any }, name: string, item: { kind: string, icon: string? })
	local set = if string.find(ui.theme.kind(), "dark", 1, true) then "dark" else "light"
	span.underline = false
	span.underline_offset = nil
	span.hover = {}
	span.color = nil
	span.bg = "$zeron.chip.bg"
	span[1] = name
	span.padding = chip_padding(span)
	span.radius = CHIP_RADIUS
	local glyph = if item.kind == "chat" then "side-chat" elseif item.kind == "image" then "gallery" else item.icon
	span.icon = if glyph
		then chip_icon { src = `assets/icons/ui/{glyph}.svg`, tint = "$zeron.chip.glyph" }
		else chip_icon { src = `assets/icons/files/{set}/{FileIcon.of(name, false)}.svg` }
end

local function invocation_chip(span: { [any]: any }, name: string)
	local glyph = if string.sub(name, 1, 1) == "/" then "command" else "magic-stick"
	if string.sub(name, 1, 1) == "$" then
		name = string.sub(name, 2)
	end
	span.color = nil
	span.underline = false
	span.underline_offset = nil
	span.hover = {}
	span.bg = "$zeron.chip.bg"
	span[1] = name
	span.padding = chip_padding(span)
	span.radius = CHIP_RADIUS
	span.icon = chip_icon { src = `assets/icons/ui/{glyph}.svg`, tint = "$zeron.chip.glyph" }
end

local URL = "https?://[%w%-%._~:/%?#%[%]@!%$&'%(%)%*%+,;=%%]+"
local function trimmed(url: string): string
	while true do
		local last = string.sub(url, -1)
		if string.find(".,;:!?'\"", last, 1, true) then
			url = string.sub(url, 1, -2)
		elseif last == ")" and select(2, string.gsub(url, "%(", "")) < select(2, string.gsub(url, "%)", "")) then
			url = string.sub(url, 1, -2)
		else
			return url
		end
	end
end
-- A chat's own link (its Copy link, `zeron://open/chat/<id>?workspace=…`),
-- written bare: a link too, which the page opens as that chat.
local CHAT_URL = "zeron://open/chat/[%w_%-]+[%w%-%._~:/%?#@!%$&'%*%+,;=%%]*"
-- The first address at or after `at`: a web one or a chat's.
local function next_url(text: string, at: number): (number?, number?)
	local s, e = string.find(text, URL, at)
	local cs, ce = string.find(text, CHAT_URL, at)
	if cs and (not s or cs < s) then
		return cs, ce
	end
	return s, e
end
-- Whether the address at `at` in `text` is the target of a Markdown link
-- that didn't take (`[label](https://exa mple.com)`, its space ending it for
-- CommonMark, which leaves the whole as words): that address is never a
-- link, whatever of it a bare address would make. It is told by the `](`
-- right before it: in the run's own words, or split across the run before
-- (`**[label]**(https://exa mple.com)`, whose `]` ends the bold run) when
-- that one is plain words. A link that did take is no words here at all.
local function link_target(prev: MarkdownRun?, text: string, at: number): boolean
	local tail = if prev and not prev.a and not prev.c and not prev.img and type(prev.x) == "string"
		then string.sub(prev.x, -2)
		else ""
	return string.sub(tail .. string.sub(text, 1, at - 1), -2) == "]("
end
local function autolinked(list: { MarkdownRun }): { MarkdownRun }
	local out: { MarkdownRun }? = nil
	for i, r in list do
		local pieces: { MarkdownRun }? = nil
		if not r.a and not r.c and not r.img and type(r.x) == "string" and (string.find(r.x, "https?://") or string.find(r.x, "zeron://open/chat/", 1, true)) then
			pieces = {}
			local at, copied = 1, 1
			while true do
				local s, e = next_url(r.x, at)
				if not s then
					break
				end
				local url = trimmed(string.sub(r.x, s, e :: number))
				if
					#url > #"https://"
					and (string.sub(url, 1, 8) ~= "zeron://" or #url > #"zeron://open/chat/")
					and not link_target(list[i - 1], r.x, s)
				then
					if s > copied then
						local before = table.clone(r)
						before.x = string.sub(r.x, copied, s - 1)
						table.insert(pieces :: any, before)
					end
					local link = table.clone(r)
					link.x = url
					link.a = url
					table.insert(pieces :: any, link)
					copied = s + #url
					at = copied
				else
					at = (e :: number) + 1
				end
			end
			if #(pieces :: any) == 0 then
				pieces = nil
			elseif copied <= #r.x then
				local rest = table.clone(r)
				rest.x = string.sub(r.x, copied)
				table.insert(pieces :: any, rest)
			end
		end
		if pieces and not out then
			out = table.move(list, 1, i - 1, 1, {})
		end
		if out then
			if pieces then
				table.move(pieces, 1, #pieces, #out + 1, out)
			else
				table.insert(out, r)
			end
		end
	end
	return out or list
end

local PENDING_LINK = "zgx:pending-link"

-- What the host may say an inline code is that makes it a link: a file, a
-- folder, a chat; `missing`, `not_link` (and what isn't known) leave it code.
local CODE_LINKS: { [string]: boolean } = {
	workspace_file = true,
	workspace_dir = true,
	outside_file = true,
	remote_outside = true,
	chat = true,
	ambiguous = true,
}

-- Whether the text is done being written, so its code can be asked about.
local function codes_ready(codes: Codes): boolean
	local settled = codes.settled
	return settled == nil or settled()
end

-- The one call a frame's code makes (its words queued by `codes_want`): what
-- the host says is a link is kept in `found`.
local function codes_flush(codes: Codes)
	codes.queued = false
	local texts = codes.queue
	codes.queue = {}
	if #texts == 0 then
		return
	end
	local ok, promise = pcall(codes.links, texts)
	if not ok or promise == nil then
		return
	end
	promise:after(function(answers: any)
		local found = table.clone(codes.found:peek())
		local changed = false
		for _, text in texts do
			local r = if type(answers) == "table" then answers[text] else nil
			if r == nil then
				-- (Not answered: asked again when it is built next.)
				codes.asked[text] = nil
			else
				local yes = CODE_LINKS[r.kind] == true
				if found[text] ~= yes then
					found[text] = yes
					changed = true
				end
			end
		end
		if changed then
			-- (The text may be gone by the time it answers.)
			pcall(function()
				codes.found:set(found)
			end)
		end
	end, function()
		-- (The host couldn't say: the words stay code, and are asked again when
		-- the paragraph is next built, a folder change or a scroll back.)
		for _, text in texts do
			codes.asked[text] = nil
		end
	end)
end

-- A paragraph's inline code asked about, once the text is written: each
-- word once per `epoch`, the frame's words in one call.
local function codes_want(codes: Codes, texts: { string })
	if not codes_ready(codes) then
		return
	end
	local epoch = if codes.epoch then codes.epoch() else ""
	if epoch ~= codes.epoch_seen then
		codes.epoch_seen = epoch
		table.clear(codes.asked)
	end
	for _, text in texts do
		if not codes.asked[text] then
			codes.asked[text] = true
			table.insert(codes.queue, text)
		end
	end
	if #codes.queue > 0 and not codes.queued then
		codes.queued = true
		ui.after(0, function()
			codes_flush(codes)
		end)
	end
end

-- What each link in `list` says in whole (its runs, the words of one link
-- being several runs when it is styled in part), by run.
local function link_labels(list: { MarkdownRun }): { [number]: string }
	local says: { [number]: string } = {}
	local i = 1
	while i <= #list do
		local a = list[i].a
		if a then
			local j, words = i, {}
			while j <= #list and list[j].a == a do
				table.insert(words, list[j].x)
				j += 1
			end
			local whole = table.concat(words)
			for k = i, j - 1 do
				says[k] = whole
			end
			i = j
		else
			i += 1
		end
	end
	return says
end

local function runs_now(list: { MarkdownRun }, style: { [string]: any }?, ctx: Ctx?, veil_id: string?): Node
	list = attached_runs(autolinked(list), ctx)
	local size, line = size_of(ctx)
	local props: { [any]: any } = {
		wrap = true,
		text_size = size,
		line_height = line,
		color = "$text.primary",
	}
	if style then
		for k, v in style do
			props[k] = v
		end
	end
	local inline = ui.theme.get("zeron.prose.code.inline")
	local f = if ctx then ctx.find else nil
	local marks: { { number } } = if f then MarkdownFind.occurrences(MarkdownFind.words(list), f.q) else {}
	local base = if f then f.n else 0
	local cur = if f then f.cur else 0
	if f then
		f.n += #marks
	end
	local pos = 0
	-- The words of the links drawn as links here (a busy cursor goes to the
	-- paragraph holding the one a click waits for).
	local drawn: { [string]: boolean } = {}
	local says = if ctx and ctx.link_chip then link_labels(list) else {}
	local codes = if ctx then ctx.codes else nil
	local veil = if ctx then ctx.veil else nil
	local fading: { VeilChunk } = {}
	if veil and veil_id then
		local flat: { string } = {}
		for _, run in list do
			table.insert(flat, if run.img then MarkdownFind.PICTURE else run.x)
		end
		fading = veil_chunks(veil, veil_id, table.concat(flat), if ctx then ctx.veil_seed else nil)
	end
	local function emit(span: { [any]: any }, text: string)
		local from, to = pos + 1, pos + #text
		pos = to
		if span.icon then
			for i, m in marks do
				if m[1] <= to and m[2] >= from then
					span.bg = if base + i == cur then "$zeron.editor.match_current" else "$zeron.editor.match"
				end
			end
			table.insert(props, ui.span(span))
			return
		end
		if #fading > 0 and #marks == 0 and span[1] == text and veil and span.padding then
			local newest: VeilChunk? = nil
			veil_pieces(fading, from, to, function(_s: number, _e: number, c: VeilChunk?)
				newest = c or newest
			end)
			if newest then
				span.color = veil_color(veil, span.color or props.color, newest)
			end
			table.insert(props, ui.span(span))
			return
		end
		if #fading > 0 and #marks == 0 and span[1] == text and veil then
			local cur_b = 0
			veil_pieces(fading, from, to, function(_s: number, e: number, c: VeilChunk?)
				local hi = if e >= to then #text else utf8_floor(text, e - from + 1)
				if hi <= cur_b then
					return
				end
				local piece = table.clone(span)
				piece[1] = string.sub(text, cur_b + 1, hi)
				cur_b = hi
				if c then
					piece.color = veil_color(veil, span.color or props.color, c)
				end
				table.insert(props, ui.span(piece))
			end)
			if cur_b < #text then
				local rest = table.clone(span)
				rest[1] = string.sub(text, cur_b + 1)
				table.insert(props, ui.span(rest))
			end
			return
		end
		if #marks == 0 or span[1] ~= text then
			table.insert(props, ui.span(span))
			return
		end
		local cur_b = 0
		for i, m in marks do
			local s, e = math.max(m[1], from), math.min(m[2], to)
			if s <= e then
				local lo = math.max(utf8_floor(text, s - from), cur_b)
				local hi = utf8_ceil(text, e - from + 1)
				if lo > cur_b then
					local before = table.clone(span)
					before[1] = string.sub(text, cur_b + 1, lo)
					table.insert(props, ui.span(before))
					cur_b = lo
				end
				if hi > cur_b then
					local hit = table.clone(span)
					hit[1] = string.sub(text, cur_b + 1, hi)
					hit.bg = if base + i == cur then "$zeron.editor.match_current" else "$zeron.editor.match"
					table.insert(props, ui.span(hit))
					cur_b = hi
				end
			end
		end
		if cur_b < #text then
			local rest = table.clone(span)
			rest[1] = string.sub(text, cur_b + 1)
			table.insert(props, ui.span(rest))
		end
	end
	for index, run in list do
		local r = run
		-- A chat's link written bare (its address its words): its chip says
		-- "Chat", not the address.
		if run.a and run.x == run.a and string.match(run.a, "^zeron://open/chat/") then
			r = table.clone(run)
			r.x = locale.s("ds.markdown.chat_link")
		end
		if run.img then
			r = table.clone(run)
			r.x = if run.x ~= "" then run.x else (string.match(run.img, "([^/]+)$") or run.img)
			r.a = run.a or run.img
		end
		local span: { [any]: any } = { r.x, literal = true }
		if r.b then
			span.weight = ui.raw(600, "semibold; a span's weight takes no token")
		end
		if r.i then
			span.italic = true
		end
		if r.s then
			span.strike = true
		end
		if r.c then
			span.font = look.code_family()
			span.bg = "$zeron.prose.code_wash"
			span.color = accented_ink(span.color)
			span.padding = { 4, 1 }
			span.radius = ui.raw(4.5, "Zeron's inline code corner")
			span.text_size = inline
			-- A file's path written as code (`src/app.rs:42`, as agents most
			-- often name one): it opens as a link to it would, its menu a
			-- file's. The page says whether it is one of the chat's (its
			-- `open` resolves it against the chat's folder). With `code`, it is
			-- a link once the host has found what it names, and only then;
			-- without, when its words read as a path.
			local open = if ctx then ctx.open else nil
			local act = if codes then (codes.open or open) else open
			local is_path = if codes then codes.found:peek()[r.x] == true else (open ~= nil and not r.a and code_path(r.x))
			if act and not r.a and is_path then
				local target = r.x
				local asked = if codes and codes.menu then codes.menu elseif ctx then ctx.link_menu else nil
				if codes then
					-- (Found: a thin dotted underline in the second ink says it
					-- can be clicked without a sound. Under the pointer it is
					-- the accent, as a link's: a span's `hover` here has only
					-- `underline` and `color`, no solid style to switch to.)
					span.underline = true
					span.underline_style = "dotted"
					span.underline_color = "$text.secondary"
					span.underline_thickness = 1
					span.hover = { underline = true, color = "$accent" }
				else
					span.underline = false
					span.hover = { underline = true }
				end
				drawn[target] = true
				span.underline_offset = 4
				span.href = target
				-- (Told it is code where the page doesn't know it by `code`: a
				-- preview's `open` says so to the host.)
				local source = if codes then nil else "code"
				span.on_click = function(e: ClickEvent): boolean
					(act :: any)(target, Links.mods(e), source)
					return true
				end
				span.context_menu = Links.menu_for(target, function(): { Links.Entry }?
					local own = if asked then asked(target) else nil
					if own ~= nil and (Links.later(own) or #(own :: { Links.Entry }) > 0) then
						return own
					end
					return Links.other(target, function()
						(act :: any)(target, nil, source)
					end)
				end)
			end
		end
		local pending = r.a == PENDING_LINK
		local chip = if r.a and not pending and ctx and ctx.link_chip and not opens(r.a) then ctx.link_chip(r.a, says[index]) else nil
		local named = (r :: any).attached
		if named and ctx and ctx.attached and ctx.attached[named] then
			attachment_chip(span, named, ctx.attached[named])
		elseif r.a and string.match(r.a, "^zeron%-invoke:") then
			invocation_chip(span, r.x)
		elseif r.a and (string.match(r.a, "^zeron%-image:%d+$") or string.match(r.a, "^zeron%-attachment:%d+$")) then
			local is_image = string.match(r.a, "^zeron%-image:") ~= nil
				or AttachmentMentions.is_image_name(r.x)
				or (ctx ~= nil and ctx.attached ~= nil and ctx.attached[r.x] ~= nil and ctx.attached[r.x].kind == "image")
			attachment_chip(span, r.x, { kind = if is_image then "image" else "file" })
		elseif r.a and string.match(r.a, "^zeron%-annotation:") then
			attachment_chip(span, r.x, { kind = "file", icon = "cursor" })
		elseif chip and chip.skill then
			invocation_chip(span, "$" .. chip.skill)
		elseif r.a and not pending and Links.inert(r.a) then
			-- Not a link (a scheme Zeron doesn't open, a web address that isn't
			-- sound): words, their underline dotted, which opens nothing; only
			-- Copy link in its menu.
			span.underline = true
			span.underline_style = "dotted"
			span.underline_offset = 4
			local target = r.a
			if Links.can_copy then
				span.context_menu = Links.menu_for(target, function(): { Links.Entry }?
					return Links.other(target, nil)
				end)
			end
		elseif r.a then
			span.color = accented_ink(span.color)
			span.underline = true
			span.underline_offset = 4
			span.hover = { underline = true, color = "$accent" }
			if not pending then
				if
					string.match(r.a, "^zeron%-file:")
					or string.match(r.a, "^zeron%-chat:")
					or string.match(r.a, "^zeron://open/chat/")
					or (chip and chip.file)
				then
					mention_chip(span, r.a, r.x, chip)
				end
				local target = r.a
				local open = if ctx then ctx.open else nil
				local asked = if ctx then ctx.link_menu else nil
				if opens(target) then
					span.href = target
					span.on_click = function(e: ClickEvent): boolean
						return Links.take(target, owner_of(ctx), Links.mods(e))
					end
				elseif open then
					drawn[target] = true
					span.href = target
					span.on_click = function(e: ClickEvent): boolean
						open(target, Links.mods(e))
						return true
					end
				end
				if opens(target) or open or asked then
					span.context_menu = Links.menu_for(target, function(): { Links.Entry }?
						local own = if asked then asked(target) else nil
						if own ~= nil then
							return own
						elseif opens(target) then
							return Links.web_items(target, owner_of(ctx), says[index])
						end
						return Links.other(target, if open
							then function()
								open(target)
							end
							else nil)
					end)
				end
			end
		end
		if r.img then
			pos += #MarkdownFind.PICTURE
			table.insert(props, ui.span(span))
		else
			emit(span, r.x)
		end
	end
	-- A click is waiting on a link here: the paragraph's cursor says so.
	local busy = if ctx then ctx.busy else nil
	if busy and next(drawn) ~= nil then
		local waiting = busy()
		if waiting ~= "" and drawn[waiting] then
			props.cursor = "progress"
		end
	end
	-- (Where the pointer is over its links, for the menu a click on one that
	-- is several things opens.)
	if next(drawn) ~= nil then
		props.on_pointer_move = MenuAt.track
	end
	return ui.rich(props)
end

local TABLE_SHORT = 20
local TABLE_FLOOR = 144
local TABLE_SHARE = 40

local function runs(list: { MarkdownRun }, style: { [string]: any }?, ctx: Ctx?, veil_id: string?): Node
	local asked = if ctx then ctx.link_chip else nil
	local codes = if ctx then ctx.codes else nil
	local busy = if ctx then ctx.busy else nil
	if not asked and not codes and not busy then
		return runs_now(list, style, ctx, veil_id)
	end
	local labels = if asked then link_labels(list) else {}
	local targets: { { string } } = {}
	-- Inline code the host may say is a link, and the words a busy cursor
	-- could mark in this paragraph.
	local texts: { string } = {}
	local seen: { [string]: boolean } = {}
	local watch: { [string]: boolean } = {}
	for i, r in list do
		-- (A chat's chip follows its chat: its title, whether it's listed.)
		if asked and r.a and r.a ~= PENDING_LINK and not opens(r.a) and (not string.match(r.a, "^zeron%-") or string.match(r.a, "^zeron%-chat:")) then
			table.insert(targets, { r.a, labels[i] })
		end
		if r.c and not r.a and not seen[r.x] then
			seen[r.x] = true
			table.insert(texts, r.x)
		end
		if busy and r.a and r.a ~= PENDING_LINK and not opens(r.a) then
			watch[r.a] = true
		end
	end
	if not codes then
		texts = {}
	elseif busy then
		for _, text in texts do
			watch[text] = true
		end
	end
	if #targets == 0 and #texts == 0 and next(watch) == nil then
		return runs_now(list, style, ctx, veil_id)
	end
	return ui.presence(function(): string
		local says: { string } = {}
		for _, t in targets do
			local chip = (asked :: any)(t[1], t[2])
			table.insert(says, if chip == nil then "-" elseif chip.skill then `s:{chip.skill}` elseif chip.chat then `c:{chip.chat.title or ""}:{chip.chat.unresolved == true}` else "f")
		end
		if codes and #texts > 0 then
			-- (Whether the words may be asked about yet, which folder they
			-- were, and what the host said of each.)
			local found = codes.found:get()
			local ready = codes_ready(codes)
			local out = { if ready then "r" else "w", if codes.epoch then codes.epoch() else "" }
			for _, text in texts do
				local yes = found[text]
				table.insert(out, if yes == nil then "-" elseif yes then "1" else "0")
			end
			table.insert(says, table.concat(out, ","))
		end
		if busy then
			local waiting = busy()
			if waiting ~= "" and watch[waiting] then
				table.insert(says, "busy")
			end
		end
		return table.concat(says, "|")
	end, function(): Node
		-- (The code in it is asked about as it is built, once its text is
		-- written.)
		if codes and #texts > 0 then
			codes_want(codes, texts)
		end
		return runs_now(list, style, ctx, veil_id)
	end)
end

local function cell_text(cell: { MarkdownRun }): string
	local flat: { string } = {}
	for _, run in cell do
		table.insert(flat, run.x)
	end
	return table.concat(flat)
end

local function is_number(text: string): boolean
	local body = string.match(text, "^%s*[~≈<>+%-−$€£]*([%d.,]*%d[%d.,]*)%s*[%a%%/°]*%s*$")
	if not body then
		return false
	end
	local unit = string.match(text, "([%a%%/°]*)%s*$") :: string
	return #unit <= 4
end

local TABLE_WIDTHS_MAX = 256
local table_widths: { [string]: number } = {}
local table_widths_n = 0

local TableBlock = ui.component(function(props: { b: any, ctx: Ctx?, veil_id: string? }): Node
	local b, ctx, veil_id = props.b, props.ctx, props.veil_id
	local count = #b.head
	local tracks: { string } = {}
	local aligns: { string } = {}
	local any_long = false
	local long: { boolean } = {}
	local heads: { string } = {}
	for c, head in b.head do
		local htext = cell_text(head)
		heads[c] = htext
		local longest = #htext
		local numbers, filled = true, 0
		for _, row in b.rows do
			local text = cell_text(row[c] or {})
			longest = math.max(longest, #text)
			if text ~= "" then
				filled += 1
				numbers = numbers and is_number(text)
			end
		end
		local said = if b.align then b.align[c] else nil
		aligns[c] = if said and said ~= "" then said elseif numbers and filled > 0 then "end" else "start"
		if longest <= TABLE_SHORT or (numbers and filled > 0) then
			tracks[c] = "max-content"
		else
			tracks[c] = `minmax(min-content, {math.clamp(longest, TABLE_SHORT, TABLE_SHARE)}fr)`
			long[c] = true
			any_long = true
		end
	end
	local key = table.concat(heads, "\31")
	if not any_long then
		tracks[count] = "minmax(max-content, 1fr)"
	end
	local function cell(content: { MarkdownRun }, c: number, head: boolean, last_row: boolean, cell_id: string?): Node
		local text: { [string]: any } = {
			class = "md-text",
			wrap = long[c] == true,
			text_size = "$zeron.prose.small.size",
			line_height = "$zeron.prose.small.line",
		}
		if head then
			text.weight = "$font.weight.medium"
			text.color = "$text.secondary"
		end
		return ui.column {
			class = "md-cell",
			min_w = if head and long[c] then ui.raw(TABLE_FLOOR, "a long column's least width") else nil,
			items = aligns[c],
			pl = if c == 1 then "$space.4" else "$space.3",
			pr = if c == count then "$space.4" else "$space.3",
			py = "$space.2",
			border_sides = { 0, 0, if last_row then 0 else 1, 0 },
			border_color = if head then "$border" else "$border.subtle",
			runs(content, text, ctx, cell_id),
		}
	end
	local cells: { Node } = {}
	for c, head in b.head do
		table.insert(cells, cell(head, c, true, #b.rows == 0, if veil_id then `{veil_id}.h{c}` else nil))
	end
	for r, row in b.rows do
		for c = 1, count do
			table.insert(cells, cell(row[c] or {}, c, false, r == #b.rows, if veil_id then `{veil_id}.r{r}.{c}` else nil))
		end
	end
	local box, content = ui.ref(), ui.ref()
	local offset = ui.use_state(0)
	local over = ui.use_state(false)
	return ui.column {
		relative = true,
		w_full = true,
		on_hover = function(inside: boolean)
			over:set(inside)
		end,
		ui.scroll_x {
			class = "md-table",
			ref = box,
			offset = offset,
			w_full = true,
			wheel_across = true,
			rounded = "$radius.xl",
			border = 1,
			border_color = "$border",
			fade_x = function(): { number }
				local at = offset:get()
				local more = (content.width or 0) - math.max(0, (box.width or 0) - 2) - at
				return { math.clamp(at, 0, 24), math.clamp(more, 0, 40) }
			end,
			ui.div {
				ref = content,
				grid = true,
				cols = function(): string
					local width = box.width
					if width and width > 2 then
						if table_widths[key] ~= width then
							if table_widths[key] == nil then
								if table_widths_n >= TABLE_WIDTHS_MAX then
									table_widths, table_widths_n = {}, 0
								end
								table_widths_n += 1
							end
							table_widths[key] = width
						end
					else
						width = table_widths[key]
					end
					return if width and width > 2 then `minmax(min-content, {width - 2})` else "max-content"
				end,
				ui.div {
					class = "md-table-grid",
					grid = true,
					justify = "stretch",
					cols = table.concat(tracks, " "),
					cells,
				},
			},
		},
		Rail {
			horizontal = true,
			offset = offset,
			extent = function(): number
				return content.width or 0
			end,
			view = function(): number
				return math.max(0, (box.width or 0) - 2)
			end,
			hint = function(): boolean
				return over:get()
			end,
		},
	}
end)

local fit = ui.persist("markdown_code_fit", false)

type CodeFind = { q: string, from: number, cur: number }
type CodeVeil = { veil: Veil, fading: { VeilChunk } }
local function code_text(text: string, lang: string, wrap: boolean?, find: CodeFind?, veil: CodeVeil?): Node
	local props: { [any]: any } = {
		wrap = wrap,
		font = "$font.mono",
		text_size = "$zeron.prose.code.size",
		line_height = "$zeron.prose.code.line",
		color = "$text.primary",
		literal = true,
		pl = "$space.4",
		pr = "$space.5",
		pb = "$space.3",
	}
	local marks = if find then MarkdownFind.occurrences(text, find.q) else {}
	local base = if find then find.from else 0
	local cur = if find then find.cur else 0
	local fading = if veil then veil.fading else {}
	if Syntax.highlighter(lang) == nil and #marks == 0 and #fading == 0 then
		props[1] = text
		return ui.text(props)
	end
	local pos = 0
	local function cut(t: string, color: any)
		local from, to = pos + 1, pos + #t
		pos = to
		local cur_b = 0
		for i, m in marks do
			local s, e = math.max(m[1], from), math.min(m[2], to)
			if s <= e then
				local lo = math.max(utf8_floor(t, s - from), cur_b)
				local hi = utf8_ceil(t, e - from + 1)
				if lo > cur_b then
					table.insert(props, ui.span { string.sub(t, cur_b + 1, lo), color = color, literal = true })
					cur_b = lo
				end
				if hi > cur_b then
					table.insert(props, ui.span {
						string.sub(t, cur_b + 1, hi),
						color = color,
						literal = true,
						bg = if base + i == cur then "$zeron.editor.match_current" else "$zeron.editor.match",
					})
					cur_b = hi
				end
			end
		end
		if cur_b < #t then
			table.insert(props, ui.span { string.sub(t, cur_b + 1), color = color, literal = true })
		end
	end
	local function piece(t: string, color: string?)
		if #fading == 0 or not veil then
			cut(t, color)
			return
		end
		local from, to = pos + 1, pos + #t
		local cur_b = 0
		veil_pieces(fading, from, to, function(_s: number, e: number, c: VeilChunk?)
			local hi = if e >= to then #t else utf8_floor(t, e - from + 1)
			if hi <= cur_b then
				return
			end
			cut(string.sub(t, cur_b + 1, hi), if c then veil_color(veil.veil, color or props.color, c) else color)
			cur_b = hi
		end)
		if cur_b < #t then
			cut(string.sub(t, cur_b + 1), color)
		end
	end
	if Syntax.highlighter(lang) == nil then
		piece(text)
		return ui.rich(props)
	end
	for i, line in Syntax.lines(text, lang) do
		if i > 1 then
			piece("\n")
		end
		for _, run in line do
			piece(run.text, run.color)
		end
	end
	return ui.rich(props)
end

local function code_shown(text: string): string
	local shown = string.gsub(string.gsub(text, "\n$", ""), "\t", "    ")
	return shown
end

local CodeBlock = ui.component(function(props: { lang: string, text: string, class: string?, provide: { [string]: any }?, find: CodeFind?, veil: CodeVeil? }): Node
	local copied = ui.use_state(false)
	local stop: (() -> ())? = nil
	local text = code_shown(props.text)
	local function copy()
		ui.clipboard.write(text)
		copied:set(true)
		if stop then
			stop()
		end
		stop = ui.after(1400, function()
			copied:set(false)
		end)
	end
	return ui.column {
		class = props.class,
		provide = props.provide,
		w_full = true,
		min_w = 0,
		rounded = "$radius.xl",
		bg = "$zeron.prose.code.bg",
		border = 1,
		border_color = "$zeron.prose.code.edge",
		overflow = "hidden",
		ui.row {
			h = 34,
			pl = "$space.4",
			pr = ui.raw(5, "even with Copy's room in the 34 strip"),
			items = "center",
			gap = "$space.1",
			selectable = false,
			focus_group = "horizontal",
			ui.text {
				if Syntax.highlighter(props.lang) then Syntax.name(props.lang) elseif props.lang == "" then "text" else props.lang,
				literal = true,
				text_size = "$font.size.xs",
				color = "$text.tertiary",
				grow = 1,
				min_w = 0,
			},
			ToggleButton {
				on = fit,
				label = locale.t("ds.markdown.fit_content") :: any,
				icon = "wrap-text",
				size = "sm",
				tooltip = locale.s("ds.markdown.fit_content"),
				rounded = ui.raw(control.nest("$radius.xl", 1, 5), "concentric with the code block, as Copy"),
			},
			ui.button {
				label = locale.t("ds.markdown.copy_code"),
				h = 24,
				px = "$space.2",
				gap = "$space.1",
				items = "center",
				rounded = ui.raw(control.nest("$radius.xl", 1, 5), "concentric with the code block: its corner less its edge and inset"),
				bg = "#00000000",
				color = "$text.tertiary",
				text_size = "$font.size.xs",
				hover = { bg = "$hover", color = "$text.primary" },
				active = { bg = "$pressed" },
				focus = { border = 0 },
				on_click = copy,
				Icon {
					name = function()
						return if copied:get() then "check" else "copy"
					end,
					size = 12,
				},
				ui.text(function()
					return if copied:get() then locale.s("ds.markdown.copied") else locale.s("common.copy")
				end),
			},
		},
		ui.presence(function(): boolean
			return fit:get()
		end, function(fitted: boolean): Node
			if fitted then
				return ui.column { w_full = true, min_w = 0, code_text(text, props.lang, true, props.find, props.veil) }
			end
			return ui.scroll_x {
				w_full = true,
				fade_x = { 16, 32 },
				fade_overflow = true,
				code_text(text, props.lang, nil, props.find, props.veil),
			}
		end, { w_full = true, min_w = 0 }),
	}
end)

local Picture = ui.component(function(props: { src: string, name: string, w: number?, h: number? }): Node
	local ok, iw, ih = pcall(ui.image_size, props.src)
	local header = ok and type(iw) == "number" and type(ih) == "number" and iw > 0 and ih > 0
	local natural = ui.use_state(if header then { w = iw :: number, h = ih :: number } else { w = 0, h = 0 })
	local function known(): boolean
		local n = natural:get()
		return n.w > 0 and n.h > 0
	end
	return ui.div {
		w_full = true,
		relative = true,
		overflow = "hidden",
		ui.show(
			function(): boolean
				return not known()
			end,
			ui.image {
				src = props.src,
				aria_hidden = true,
				absolute = true,
				left = 0,
				top = 0,
				w = 1,
				h = 1,
				opacity = 0,
				pointer_events = "none",
				on_load = function(size: { w: number, h: number })
					if size.w > 0 and size.h > 0 then
						natural:set({ w = size.w, h = size.h })
					end
				end,
			}
		),
		ui.show(
			known,
			ui.div {
				w_full = true,
				max_w = function(): number
					local n = natural:get()
					if props.w then
						return props.w
					elseif props.h and n.h > 0 then
						return props.h * n.w / n.h
					end
					return n.w
				end,
				aspect = function(): number
					local n = natural:get()
					return if n.h > 0 then n.w / n.h else 1
				end,
				cursor = "zoom_in",
				role = "button",
				label = locale.t("ds.markdown.view_named", { name = props.name }),
				focusable = true,
				on_click = function()
					local n = natural:peek()
					Lightbox.open({ { src = props.src, name = props.name, w = n.w, h = n.h } }, 1, `markdown:{props.src}`)
				end,
				on_key = function(e: KeyEvent): boolean?
					if (e.key == "Enter" or e.key == " " or e.key == "Space") and not (e.cmd or e.ctrl or e.alt) then
						local n = natural:peek()
						Lightbox.open({ { src = props.src, name = props.name, w = n.w, h = n.h } }, 1, `markdown:{props.src}`)
						return true
					end
					return nil
				end,
				ui.image { src = props.src, aria_hidden = true, w_full = true, h_full = true, fit = "contain" },
			}
		),
	}
end)

local blocks: (list: { MarkdownBlock }, ink: string?, ctx: Ctx?, prefix: string?) -> { Node }

local function marker(ordered: boolean, n: number, ctx: Ctx?): Node
	local size, line = size_of(ctx)
	if ordered then
		return ui.text {
			`{n}.`,
			aria_hidden = true,
			w = 24,
			shrink = 0,
			tabular = true,
			text_size = size,
			line_height = line,
			color = "$zeron.prose.marker",
		}
	end
	return ui.row {
		aria_hidden = true,
		w = 24,
		h = line,
		shrink = 0,
		items = "center",
		pl = "$space.1",
		ui.div { w = 5, h = 5, rounded = "$radius.full", bg = "$zeron.prose.marker" },
	}
end

local function pending_height(b: any): number
	local lines = math.max(1, b.lines or 1)
	local hint = b.hint
	if hint == "code" then
		return math.max(1, lines - 2) * 19 + 56
	elseif hint == "h" then
		return 34
	elseif hint == "hr" then
		return 24
	elseif hint == "table" then
		return math.max(1, lines - 1) * 36
	elseif hint == "p" then
		local bytes = math.max(1, (b.to or 0) - (b.from or 0) + 1)
		return math.max(lines, math.ceil(bytes / 85)) * 22
	end
	return lines * 22
end

local function block(b: MarkdownBlock, ink: string?, ctx: Ctx?, veil_id: string?): Node
	if (b :: any).t == "pending" then
		return ui.div { w_full = true, h = pending_height(b) }
	end
	if b.t == "p" then
		local style = if ink then { color = ink } else nil
		local pictures = if ctx then ctx.pictures else nil
		if pictures then
			local pieces: { Node } = {}
			local words: { MarkdownRun } = {}
			local shown: { any } = {}
			local part = 0
			local function part_id(): string?
				if not veil_id then
					return nil
				end
				part += 1
				return if part == 1 then veil_id else `{veil_id}.p{part}`
			end
			local function worded(): boolean
				for _, w in words do
					if w.img or string.find(w.x, "%S") then
						return true
					end
				end
				return false
			end
			local function show()
				if #shown == 1 then
					table.insert(pieces, block(shown[1], ink, ctx, nil))
				elseif #shown > 1 then
					table.insert(pieces, block({ t = "pics", list = shown } :: any, ink, ctx, nil))
				end
				shown = {}
			end
			for _, r in b.s do
				if r.img and pictures.resolve(r.img) ~= nil then
					if worded() then
						show()
						table.insert(pieces, runs(words, style, ctx, part_id()))
					end
					words = {}
					table.insert(shown, { t = "img", src = r.img, alt = r.x })
				else
					table.insert(words, r)
				end
			end
			if #pieces > 0 or #shown > 0 then
				show()
				if worded() then
					table.insert(pieces, runs(words, style, ctx, part_id()))
				end
				return ui.column {
					w_full = true,
					min_w = 0,
					gap = if ctx and ctx.small then "$space.3" else "$space.4",
					pieces,
				}
			end
		end
		return runs(b.s, style, ctx, veil_id)
	elseif b.t == "h" then
		local level = math.min(b.l, 3)
		local key = `zeron.prose.h{level}`
		local small = ctx ~= nil and ctx.small == true
		return runs(b.s, {
			heading = b.l,
			weight = "$font.weight.semibold",
			text_size = if small then SMALL_SIZE else `${key}.size`,
			line_height = if small then SMALL_LINE else `${key}.line`,
			letter_spacing = if level == 1 then -0.3 else nil,
			color = ink,
			pt = if level < 3 then "$space.3" else "$space.1",
			mb = ui.raw(-6, "a heading sits closer to what it heads"),
			class = "md-heading",
		}, ctx, veil_id)
	elseif b.t == "code" and b.lang == "math" then
		return ui.div {
			provide = { tex = token.block(b.text) },
			w_full = true,
			min_w = 0,
			Math.Display(b.text, function(): Node
				return CodeBlock { lang = b.lang, text = b.text, class = "md-math" }
			end),
		}
	elseif b.t == "code" then
		local lang = string.gsub(string.lower(b.lang or ""), "[^%w_-]", "-")
		local f = if ctx then ctx.find else nil
		local find: CodeFind? = nil
		if f then
			find = { q = f.q, from = f.n, cur = f.cur }
			f.n += #MarkdownFind.occurrences(b.text, f.q)
		end
		local veil = if ctx then ctx.veil else nil
		local code_veil = if veil and veil_id then { veil = veil, fading = veil_chunks(veil, veil_id, code_shown(b.text), if ctx then ctx.veil_seed else nil) } else nil
		if lang == "mermaid" then
			local source = if ctx then ctx.source else nil
			local code = b.text
			return ui.div {
				provide = { code = token.block({ lang = b.lang or "", source = b.text }) },
				w_full = true,
				min_w = 0,
				Mermaid.Diagram {
					text = b.text,
					lang = b.lang,
					writing = if source
						then function(): boolean
							return Mermaid.writing(source(), code)
						end
						else nil,
					code = function(): Node
						return CodeBlock { lang = b.lang, text = b.text, find = find, veil = code_veil, class = `md-code lang-{lang}` }
					end,
				},
			}
		end
		return ui.div {
			provide = { code = token.block({ lang = b.lang or "", source = b.text }) },
			w_full = true,
			min_w = 0,
			CodeBlock {
				lang = b.lang,
				text = b.text,
				find = find,
				veil = code_veil,
				class = if lang ~= "" then `md-code lang-{lang}` else "md-code",
			},
		}
	elseif b.t == "ul" or b.t == "ol" then
		local items: { Node } = {}
		local ordered = b.t == "ol"
		local start = if b.t == "ol" then b.start else 1
		for i, item in b.items do
			local done = if ctx and ctx.task then task_of(item) else nil
			local k = if done ~= nil and ctx then ctx.tasks[item] else nil
			local lead = marker(ordered, start + i - 1, ctx)
			local body = item
			if done ~= nil and k and ctx and ctx.task then
				local tick, is_done = ctx.task, done
				body = without_box(item)
				lead = ui.row {
					w = 24,
					h = LINE,
					shrink = 0,
					items = "center",
					Checkbox {
						value = function(): boolean
							return is_done
						end,
						bare = true,
						name = locale.t("ds.markdown.done") :: any,
						on_change = function(on: boolean)
							tick(k, on)
						end,
					},
				}
			end
			table.insert(
				items,
				ui.row {
					role = "listitem",
					w_full = true,
					items = "start",
					lead,
					ui.column { grow = 1, min_w = 0, gap = "$space.2", blocks(body, ink, ctx, if veil_id then `{veil_id}.i{i}` else nil) },
				}
			)
		end
		return ui.column { role = "list", w_full = true, gap = "$zeron.space.tight", items }
	elseif b.t == "quote" then
		return ui.row {
			class = "md-quote",
			w_full = true,
			gap = "$space.4",
			ui.div { w = 2, shrink = 0, rounded = "$radius.full", bg = "$zeron.prose.quote_rail" },
			ui.column { grow = 1, min_w = 0, gap = "$space.3", blocks(b.b, "$text.secondary", ctx, if veil_id then `{veil_id}.q` else nil) },
		}
	elseif b.t == "hr" then
		return ui.div { w_full = true, h = 1, my = "$space.2", bg = "$border" }
	elseif b.t == "table" then
		return TableBlock { b = b, ctx = ctx, veil_id = veil_id }
	elseif (b.t == "img" or b.t == "pics") and ctx and ctx.pictures then
		local pictures = ctx.pictures :: ReplyPicture.Pictures
		local group = ctx.group or "reply"
		local function set(): { ReplyPicture.Entry }
			return orders[group] or {}
		end
		local members: { any } = if b.t == "pics" then (b :: any).list else { b }
		local out: { Node } = {}
		local run: { ReplyPicture.Entry } = {}
		local function flush()
			if #run == 1 then
				table.insert(out, ReplyPicture.Single { pictures = pictures, src = run[1].src, alt = run[1].alt, group = group, set = set, open_link = ctx.open, link_menu = ctx.link_menu })
			elseif #run > 1 then
				local these = run
				table.insert(out, ReplyPicture.Run {
					pictures = pictures,
					items = function(): { ReplyPicture.Entry }
						return these
					end,
					group = group,
					set = set,
					open_link = ctx.open,
					link_menu = ctx.link_menu,
				})
			end
			run = {}
		end
		for idx, it in members do
			if pictures.resolve(it.src) ~= nil then
				enlist(group, it)
				table.insert(run, { src = it.src, alt = it.alt })
			else
				flush()
				local words = if it.alt ~= "" then it.alt else (string.match(it.src, "([^/]+)$") or it.src)
				table.insert(out, ui.div { class = "md-image", min_w = 0, runs({ { x = words, a = it.src } :: any }, nil, ctx, if veil_id then `{veil_id}.m{idx}` else nil) })
			end
		end
		flush()
		if #out == 1 then
			return out[1]
		end
		return ui.column { w_full = true, min_w = 0, gap = "$space.3", out }
	elseif b.t == "pics" then
		local out: { Node } = {}
		for _, it in (b :: any).list do
			table.insert(out, block(it, ink, ctx, nil))
		end
		return ui.column { w_full = true, min_w = 0, gap = "$space.3", out }
	elseif b.t == "img" then
		local alt = ui.text { b.alt, literal = true, italic = true, color = "$text.tertiary", text_size = SIZE, class = "md-image" }
		if not (ctx and ctx.image) then
			return alt
		end
		local resolve, wanted = ctx.image, b.src
		return ui.div {
			class = "md-image",
			min_w = 0,
			ui.presence(function(): string
			return resolve(wanted) or ""
		end, function(src: string): Node
			if src == "" then
				return alt
			end
			local name = if b.alt ~= "" then b.alt else (string.match(wanted, "([^/]+)$") or wanted)
			local w, h = nil :: number?, nil :: number?
			if ctx.image_size then
				w, h = ctx.image_size(wanted)
			end
			return Picture { src = src, name = name, w = w, h = h }
		end),
		}
	end
	return ui.div {}
end

function blocks(list: { MarkdownBlock }, ink: string?, ctx: Ctx?, prefix: string?): { Node }
	local out: { Node } = {}
	local has_veil = ctx ~= nil and ctx.veil ~= nil
	for i, b in list do
		local id = if has_veil then (if prefix then `{prefix}.{i}` else tostring(i)) else nil
		table.insert(out, block(b, ink, ctx, id))
	end
	return out
end

local KEPT_MOST = 8192
local function kept<T>(key: string): { get: (string) -> T?, set: (string, T) -> () }
	local carried = ui.state(key, {} :: { [string]: T })
	local now: { [string]: T } = table.clone(carried:peek())
	local older: { [string]: T } = {}
	local count = 0
	for _ in now do
		count += 1
	end
	local function set(k: string, value: T)
		if now[k] == nil then
			if count >= KEPT_MOST then
				now, older, count = {}, now, 0
			end
			count += 1
		end
		now[k] = value
	end
	ui.on_cleanup(function()
		local all = table.clone(older)
		for k, value in now do
			all[k] = value
		end
		carried:set(all)
	end)
	return {
		get = function(k: string): T?
			local value = now[k]
			if value == nil then
				value = older[k]
				if value ~= nil then
					set(k, value)
				end
			end
			return value
		end,
		set = set,
	}
end
local HEIGHTS = kept("markdown_window_heights") :: { get: (string) -> number?, set: (string, number) -> () }
local NEAR = kept("markdown_window_near") :: { get: (string) -> boolean?, set: (string, boolean) -> () }
local EMPTY_BLOCKS: { MarkdownBlock } = {}
local OVERSCAN = 600
local CHUNK = 16

local function estimate(b: any): number
	local function chars(runs: any): number
		local n = 0
		for _, r in runs or {} do
			n += #(r.x or "")
		end
		return n
	end
	local t = b.t
	if t == "pending" then
		return pending_height(b)
	elseif t == "p" then
		return math.max(1, math.ceil(chars(b.s) / 85)) * 22
	elseif t == "h" then
		return 34
	elseif t == "code" then
		local lines = 1
		for _ in string.gmatch(b.text or "", "\n") do
			lines += 1
		end
		return lines * 19 + 56
	elseif t == "ul" or t == "ol" then
		local h = 0
		for _, item in b.items or {} do
			for _, inner in item do
				h += estimate(inner)
			end
		end
		return math.max(h, 22)
	elseif t == "quote" then
		local h = 0
		for _, inner in b.b or {} do
			h += estimate(inner)
		end
		return math.max(h, 22)
	elseif t == "table" then
		local h = 37
		for _, row in b.rows or {} do
			local longest = 0
			for _, cell in row do
				longest = math.max(longest, #cell_text(cell))
			end
			h += 17 + 20 * math.max(1, math.ceil(longest / 64))
		end
		return h
	elseif t == "img" then
		return 412
	elseif t == "pics" then
		return 240 * math.ceil(#((b :: any).list or {}) / 3)
	end
	return 24
end

local top_lists = 0
local function own_list(): State<{ any }>
	local ok, made = pcall(function(): State<{ any }>
		return ui.use_state({} :: { any })
	end)
	if ok then
		return made
	end
	top_lists += 1
	local list = ui.state(`markdown_blocks_{top_lists}`, {} :: { any })
	list:set({})
	return list
end

-- What was found of a text's inline code: a component's state, or, built at
-- a script's top level (where there is none), the script's under a name of
-- its own, emptied as it's made (as `own_list`).
local top_found = 0
local function own_found(): State<{ [string]: boolean }>
	local ok, made = pcall(function(): State<{ [string]: boolean }>
		return ui.use_state({} :: { [string]: boolean })
	end)
	if ok then
		return made
	end
	top_found += 1
	local found = ui.state(`markdown_code_found_{top_found}`, {} :: { [string]: boolean })
	found:set({})
	return found
end

return function(props: Props): Node
	local text = props.text
	local opts: MarkdownOptions = { key = props.key, breaks = props.breaks }
	-- Its inline code, asked of the host once it is written (`code`).
	local codes: Codes? = nil
	local code = props.code
	if code and code.links then
		codes = {
			links = code.links,
			epoch = code.epoch,
			open = code.open,
			menu = code.menu,
			settled = props.settled,
			found = own_found(),
			asked = {},
			queue = {},
			queued = false,
			epoch_seen = "",
		}
	end
	local ctx: Ctx? = if props.image or props.open or props.owner or props.link_menu or props.link_chip or codes or props.busy or props.attached or props.task or props.pictures or props.small
		then { image = props.image, image_size = props.image_size, open = props.open, owner = props.owner, link_menu = props.link_menu, link_chip = props.link_chip, codes = codes, busy = props.busy, attached = props.attached, task = props.task, tasks = {}, pictures = props.pictures, group = props.group, small = props.small }
		else nil
	if type(text) == "function" then
		ctx = ctx or { tasks = {} }
		;(ctx :: Ctx).source = text
	end
	if props.veil and props.key and not Motion.reduced_now() then
		local v = veil_of(props.key, props.veil_seed == true)
		v.tick = ui.use_state(0)
		if v.seeding then
			ui.after(0, function()
				v.seeding = false
			end)
		end
		ctx = ctx or ({ tasks = {} } :: any)
		;(ctx :: any).veil = v
	end
	local ink = props.ink
	local column: { [any]: any } = { w_full = true, min_w = 0, gap = if props.small then "$space.3" else "$space.4" }
	local track = props.track
	local function boxed(node: Node): Node
		if not track then
			return node
		end
		local r = ui.ref()
		ui.on_cleanup(track(r))
		return ui.div { ref = r, w_full = true, min_w = 0, node }
	end
	local find = props.find
	local function marked(b: MarkdownBlock, n: number, q: string?, k: number, seed: boolean?): Node
		local id = if ctx and ctx.veil then tostring(n) else nil
		local use_ctx = ctx
		if seed and ctx and ctx.veil then
			local seeded = table.clone(ctx)
			seeded.veil_seed = true
			use_ctx = seeded
		end
		if not find or not q or q == "" then
			return boxed(block(b, ink, use_ctx, id))
		end
		local mine: Ctx = if use_ctx then table.clone(use_ctx) else { tasks = {} }
		mine.find = { q = string.lower(q), cur = k, n = 0 }
		local node = block(b, ink, mine, id)
		local reveal = (find :: Find).reveal
		if k == 0 or not reveal then
			return boxed(node)
		end
		local r = ui.ref()
		ui.after(0, function()
			reveal(r)
		end)
		return boxed(ui.div {
			ref = r,
			w_full = true,
			min_w = 0,
			mb = if b.t == "h" then ui.raw(-6, "a heading sits closer to what it heads") else nil,
			node,
		})
	end
	local function run_find(at: number): string
		if not find then
			return ""
		end
		local f = find :: Find
		local q = f.query()
		if q == "" then
			return ""
		end
		local c = f.current()
		if c and c.key == f.key and (c.block - 1) // CHUNK + 1 == at then
			return `|{c.block}:{c.k}|{q}`
		end
		return `|0:0|{q}`
	end
	local function top(b: MarkdownBlock, n: number): Node
		local id = if ctx and ctx.veil then tostring(n) else nil
		if not find then
			return boxed(block(b, ink, ctx, id))
		end
		local f = find :: Find
		local r = ui.ref()
		return boxed(ui.div {
			ref = r,
			w_full = true,
			min_w = 0,
			mb = if b.t == "h" then ui.raw(-6, "a heading sits closer to what it heads") else nil,
			ui.presence(function(): string
				local q = f.query()
				if q == "" then
					return "-"
				end
				local c = f.current()
				local k = if c and c.key == f.key and c.block == n then c.k else 0
				return `{k}:{q}`
			end, function(sig: string): Node
				local k, q = string.match(sig, "^(%d+):(.*)$")
				local mine: Ctx = if ctx then table.clone(ctx) else { tasks = {} }
				mine.find = if q and q ~= "" then { q = string.lower(q), cur = tonumber(k) or 0, n = 0 } else nil
				if mine.find and mine.find.cur > 0 and f.reveal then
					local reveal = f.reveal
					ui.after(0, function()
						reveal(r)
					end)
				end
				return block(b, ink, mine, id)
			end, { w_full = true, min_w = 0 }),
		})
	end
	local window = props.window
	local judges: { [number]: () -> boolean } = {}
	local function windowed(run: State<{ MarkdownBlock }>, at: number, after: () -> number): Node
		local w = window :: {
			key: string,
			view: Ref,
			offset: State<number>,
			live: (() -> boolean)?,
			at_end: State<boolean>?,
			row: Ref?,
		}
		local k = `{w.key}:{at}`
		local function last(): boolean
			return after() == 0
		end
		local was_near = NEAR.get(k)
		local near = ui.use_state(if was_near ~= nil then was_near else after() < 1)
		local function guess(): number
			local h = 0
			for _, b in run:peek() do
				h += estimate(b) + 16
			end
			return h
		end
		local held = ui.use_state(HEIGHTS.get(k) or guess())
		local r = ui.ref()
		local returning = false
		local seen: boolean? = nil
		local flips = 0
		local flip_reset = false
		local latched = ui.use_state(false)
		local latched_off, latched_vw, latched_vh = 0, 0, 0
		local viewport_moved = false
		local function judge(): boolean
			if seen == nil then
				return near:peek()
			end
			local live = w.live
			local c = if find then find.current() else nil
			local holds = c ~= nil and find ~= nil and c.key == w.key and (c.block - 1) // CHUNK + 1 == at
			local raw_shows = (live ~= nil and live() and last()) or holds or seen :: boolean
			local shows = raw_shows
			if near:peek() ~= shows then
				flips += 1
				if not flip_reset then
					flip_reset = true
					ui.after(0, function()
						flips = 0
						flip_reset = false
						if latched:peek() then
							local recheck = viewport_moved
							viewport_moved = false
							latched_off = w.offset:peek()
							latched_vw = w.view.width or 0
							latched_vh = w.view.height or 0
							if recheck and seen == false then
								latched:set(false)
								judge()
							end
						else
							viewport_moved = false
						end
					end)
				end
				if flips >= 6 then
					shows = true
					if not raw_shows then
						latched_off = w.offset:peek()
						latched_vw = w.view.width or 0
						latched_vh = w.view.height or 0
						viewport_moved = false
						if not latched:peek() then
							latched:set(true)
						end
					end
				end
			end
			if raw_shows and latched:peek() then
				viewport_moved = false
				latched:set(false)
			end
			if NEAR.get(k) ~= shows then
				NEAR.set(k, shows)
			end
			if near:peek() ~= shows then
				returning = shows
				near:set(shows)
			end
			return shows
		end
		ui.effect(function()
			if not latched:get() then
				return
			end
			local off = w.offset:get()
			local vw, vh = w.view.width or 0, w.view.height or 0
			local resized = math.abs(vw - latched_vw) >= 0.5 or math.abs(vh - latched_vh) >= 0.5
			local scrolled = math.abs(off - latched_off) >= 0.5
			if resized or scrolled then
				if flips == 0 then
					viewport_moved = false
					latched:set(false)
					judge()
				elseif resized then
					viewport_moved = true
				end
			end
		end)
		judges[at] = judge
		return ui.div {
			ref = r,
			w_full = true,
			min_w = 0,
			visible_margin = OVERSCAN,
			on_visible = function(visible: boolean)
				seen = visible
				judge()
			end,
			on_resize = function(size: { w: number, h: number })
				local was = held:peek()
				local back = returning
				returning = false
				local last_height = HEIGHTS.get(k)
				if last_height == nil or math.abs(size.h - last_height) >= 0.5 then
					HEIGHTS.set(k, size.h)
				end
				if math.abs(size.h - was) < 0.5 then
					return
				end
				held:set(size.h)
				if not back or (w.at_end and w.at_end:peek()) then
					return
				end
				local el, view = r:peek(), w.view:peek()
				local row = if w.row then w.row:peek() else nil
				local row_above = row ~= nil
					and view ~= nil
					and row.y ~= nil
					and row.height ~= nil
					and view.y ~= nil
					and (row.y :: number) + (row.height :: number) <= (view.y :: number)
				if el and view and el.y and view.y and (el.y :: number) < (view.y :: number) and not row_above then
					w.offset:set(math.max(0, w.offset:peek() + size.h - was))
				end
			end,
			ui.presence(function(): string
				return if near:get() then "built" .. run_find(at) else "held"
			end, function(kind: string): Node
				if string.sub(kind, 1, 5) == "built" then
					local cb, ck, q = string.match(kind, "^built|(%d+):(%d+)|(.*)$")
					local cur_block, cur_k = tonumber(cb) or 0, tonumber(ck) or 0
					local settled_run = after() > 0 or (w.live ~= nil and not w.live())
					return ui.column {
						w_full = true,
						min_w = 0,
						gap = "$space.4",
						ui.each(ui.computed(function(): { MarkdownBlock }
							return run:get() or EMPTY_BLOCKS
						end), function(b: MarkdownBlock, i: number)
							local n = (at - 1) * CHUNK + i
							return marked(b, n, q, if n == cur_block then cur_k else 0, settled_run)
						end),
					}
				end
				return ui.div {
					w_full = true,
					h = function(): number
						return held:get()
					end,
				}
			end),
		}
	end

	if window and type(text) == "function" then
		opts.key = opts.key or `md:{window.key}`
		opts.lazy = true
	end
	if type(text) == "function" then
		local items = own_list()
		local shown: { any } = {}
		local shown_blocks: { MarkdownBlock } = {}
		ui.effect(function()
			if window and find then
				local c = find.current()
				opts.first = if c and c.key == window.key then c.block else nil
			end
			local list = parse(text(), opts)
			if ctx and ctx.task then
				ctx.tasks = {}
				number_tasks(list, ctx.tasks)
			end
			local from = math.min(MarkdownFind.settled(list), #shown_blocks) + 1
			if from > 1 and shown_blocks[from - 1] ~= list[from - 1] then
				from = 1
			end
			while from <= #list and shown_blocks[from] == list[from] do
				from += 1
			end
			local wanted: { any } = if window then {} else list
			local first = from
			if window then
				local at = (from - 1) // CHUNK + 1
				first = at
				for n = (at - 1) * CHUNK + 1, #list do
					local r = (n - 1) // CHUNK + 1
					if not wanted[r] then
						wanted[r] = { at = r, blocks = {} }
					end
					table.insert(wanted[r].blocks, list[n])
				end
			end
			local count = if window then (#list + CHUNK - 1) // CHUNK else #list
			if first > count and #shown == count then
				shown_blocks = list
				return
			end
			ui.batch(function()
				for i = first, count do
					local item = wanted[i]
					if i <= #shown then
						if shown[i] ~= item then
							items:set_key(i, item)
						end
					else
						items:push(item)
					end
					shown[i] = item
				end
				for i = #shown, count + 1, -1 do
					items:remove(i)
					shown[i] = nil
				end
			end)
			shown_blocks = list
		end)
		if window then
			local runs = items
			local live = (window :: any).live :: (() -> boolean)?
			ui.effect(function()
				if find then
					find.current()
				end
				if live then
					live()
				end
				for at = 1, runs:len() do
					local j = judges[at]
					if j then
						j()
					end
				end
			end)
			column[1] = ui.each(runs, function(run: any, _i: any, row: State<any>)
				return windowed(ui.computed(function(): { MarkdownBlock }
					local r = row:get()
					return if r then r.blocks else EMPTY_BLOCKS
				end) :: any, run.at, function(): number
					return runs:len() - run.at
				end)
			end, {
				key = function(run: any): string
					return tostring(run.at)
				end,
			})
		else
			column[1] = ui.each(items, function(b: MarkdownBlock, i: number)
				return top(b, i)
			end)
		end
	elseif track then
		local out: { Node } = {}
		local list = parse(text, opts)
		if ctx and ctx.task then
			number_tasks(list, ctx.tasks)
		end
		for i, b in list do
			table.insert(out, top(b, i))
		end
		column[1] = out
	else
		local list = parse(text, opts)
		if ctx and ctx.task then
			number_tasks(list, ctx.tasks)
		end
		if find then
			local out: { Node } = {}
			for i, b in list do
				table.insert(out, top(b, i))
			end
			column[1] = out
		else
			column[1] = blocks(list, ink, ctx)
		end
	end
	return ui.column(column)
end
