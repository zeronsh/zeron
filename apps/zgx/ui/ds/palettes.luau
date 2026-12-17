local M = {}

export type Palette = {
	id: string,
	name: string,
	kind: string,
	background: string,
	raised: string,
	text: string,
	muted: string,
	faint: string,
	accent: string,
	danger: string,
	warning: string,
	success: string,
	syntax: { string },
	entry: string?,
	shell: string?,
	card: string?,
	terminal: string?,
	ansi: { string }?,
}

export type Family = { name: string?, dark: Palette?, light: Palette?, tokens: { [string]: any }? }
export type Slots = { dark: Palette?, light: Palette? }

export type Fix = { role: string, from: string, to: string, min: number }

local OWN = { ["zeron-dark"] = true, ["zeron-light"] = true }

local library: State<any>? = nil
function M.library(): State<any>
	if library == nil then
		library = ui.shared("themes.library", { state = "loading", list = {}, entries = {} } :: any)
	end
	return library :: State<any>
end

function M.find(id: string?): Palette?
	if type(id) ~= "string" then
		return nil
	end
	for _, p in (M.library():get().list or {}) :: { Palette } do
		if p.id == id then
			return p
		end
	end
	return nil
end

local WHITE, BLACK = "#ffffff", "#000000"

local function parse(c: string): (number, number, number, number)
	local h = string.gsub(c, "^#", "")
	if #h == 3 or #h == 4 then
		h = string.gsub(h, "%x", "%0%0")
	end
	local function at(i: number): number?
		return tonumber(string.sub(h, i, i + 1), 16)
	end
	return at(1) or 0, at(3) or 0, at(5) or 0, if #h >= 8 then at(7) or 255 else 255
end

local function hex(r: number, g: number, b: number, a: number?): string
	local function byte(x: number): string
		return string.format("%02x", math.clamp(math.floor(x + 0.5), 0, 255))
	end
	local alpha = if a and a < 255 then byte(a) else ""
	return `#{byte(r)}{byte(g)}{byte(b)}{alpha}`
end

function M.mix(a: string, b: string, t: number): string
	local t_ = math.clamp(t, 0, 1)
	local ar, ag, ab, aa = parse(a)
	local br, bg, bb, ba = parse(b)
	return hex(ar + (br - ar) * t_, ag + (bg - ag) * t_, ab + (bb - ab) * t_, aa + (ba - aa) * t_)
end

function M.alpha(c: string, a: number): string
	local r, g, b = parse(c)
	return hex(r, g, b, math.clamp(a, 0, 1) * 255)
end

local function luminance(c: string): number
	local r, g, b = parse(c)
	local function linear(ch: number): number
		local v = ch / 255
		return if v <= 0.04045 then v / 12.92 else ((v + 0.055) / 1.055) ^ 2.4
	end
	return 0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b)
end

function M.contrast(ink: string, under: string): number
	local r, g, b, a = parse(ink)
	if a < 255 then
		local ur, ug, ub = parse(under)
		local t = a / 255
		ink = hex(r * t + ur * (1 - t), g * t + ug * (1 - t), b * t + ub * (1 - t))
	end
	local x, y = luminance(ink), luminance(under)
	return (math.max(x, y) + 0.05) / (math.min(x, y) + 0.05)
end

local function least(ink: string, unders: { string }): number
	local worst = math.huge
	for _, u in unders do
		worst = math.min(worst, M.contrast(ink, u))
	end
	return worst
end

function M.ensure(c: string, unders: { string }, min: number): string
	if least(c, unders) >= min then
		return c
	end
	local target = if M.contrast(BLACK, unders[1]) >= M.contrast(WHITE, unders[1]) then BLACK else WHITE
	for step = 1, 20 do
		local candidate = M.mix(c, target, step / 20)
		if least(candidate, unders) >= min then
			return candidate
		end
	end
	return target
end

function M.on(c: string): string
	return if M.contrast(WHITE, c) >= M.contrast(BLACK, c) then WHITE else BLACK
end

local SYNTAX = {
	{ "comment", "url" },
	{ "keyword", "heading", "hunk", "macro", "operator" },
	{ "string" },
	{ "number", "constant", "strong" },
	{ "type" },
	{ "function", "link", "label" },
	{ "property" },
	{ "variable", "emphasis" },
	{ "punctuation" },
	{ "tag" },
	{ "attribute", "escape", "regex" },
	{},
}
local QUIET = { [1] = true, [9] = true }

local STATUS = {
	connecting = "info",
	waiting = "faint",
	input = "accent",
	approval = "warning",
	plan = "accent",
	done = "success",
	failed = "danger",
	limited = "warning",
}

local SERIES = { teal = 7, amber = 4, rose = 2, violet = 6, lime = 3, sky = 5 }

local function terminal(out: { [string]: any }, p: Palette, dark: boolean, surfaces: { string }, card: string, text: string, accent: string, ensure: (string, string, { string }, number) -> string)
	out["terminal.background"] = card
	out["terminal.foreground"] = text
	out["terminal.cursor"] = accent
	out["terminal.cursor_text"] = M.on(accent)
	out["terminal.selection_background"] = M.mix(card, accent, if dark then 0.35 else 0.24)
	out["terminal.selection_foreground"] = text
	for i, c in p.ansi or {} do
		local n = i - 1
		local dim = if dark then n == 0 or n == 8 else n == 7 or n == 15
		out[`terminal.ansi.{n}`] = ensure(`terminal.ansi.{n}`, c, surfaces, if dim then 3 else 4.5)
	end
end

function M.tokens(p: Palette): ({ [string]: any }?, { Fix })
	local fixes: { Fix } = {}
	local dark = p.kind ~= "light" and p.kind ~= "high-contrast-light"
	local function pick(on_dark: any, on_light: any): any
		return if dark then on_dark else on_light
	end
	local function ensure(role: string, c: string, unders: { string }, min: number): string
		local out = M.ensure(c, unders, min)
		if out ~= c then
			table.insert(fixes, { role = role, from = c, to = out, min = min })
		end
		return out
	end
	local a = M.alpha
	if OWN[p.id] then
		local card = p.card or p.background
		local menu = M.mix(card, p.raised, pick(0.34, 0.02))
		local own: { [string]: any } = {}
		terminal(own, p, dark, { p.background, p.shell or p.background, card, menu }, card, p.text, p.accent, ensure)
		return own, fixes
	end

	local bg = p.background
	local shell = p.shell or bg
	local card = p.card or bg
	local raised = p.raised
	local menu = M.mix(card, raised, pick(0.34, 0.02))
	local surfaces = { bg, shell, card, menu }
	local code = { bg, card }

	local text = ensure("text.primary", p.text, surfaces, 4.5)
	local muted = ensure("text.secondary", p.muted, surfaces, 4.5)
	local faint = ensure("text.tertiary", p.faint, surfaces, 3)
	local ansi = p.ansi or {}
	local fill = {
		accent = ensure("accent", p.accent, { bg }, 3),
		danger = ensure("danger", p.danger, { bg }, 3),
		warning = ensure("warning", p.warning, { bg }, 3),
		success = ensure("success", p.success, { bg }, 3),
		info = ensure("info", ansi[if dark then 13 else 5] or p.accent, { bg }, 3),
	}
	local ink: { [string]: string } = { faint = faint }
	for tone, c in fill do
		ink[tone] = ensure(`{tone} ink`, c, surfaces, 4.5)
	end

	local tint = a(bg, pick(0.8, 0.72))
	local out: { [string]: any } = {
		["zeron.window"] = bg,
		background = tint,
		["glass.tint"] = tint,
		["popover.bg"] = pick(M.mix(raised, card, 0.25), card),
		["surface.sunken"] = pick(a(M.mix(shell, BLACK, 0.45), 0.76), a(text, 0.05)),
		["surface.base"] = pick(a(text, 0.03), a(card, 0.4)),
		["surface.raised"] = pick(a(text, 0.06), a(card, 0.78)),
		["surface.overlay"] = pick(a(menu, 0.88), a(card, 0.9)),
		["text.primary"] = text,
		["text.secondary"] = muted,
		["text.tertiary"] = faint,
		["text.disabled"] = a(text, 0.28),
		border = a(text, pick(0.07, 0.14)),
		["border.subtle"] = a(text, pick(0.04, 0.09)),
		["border.strong"] = a(text, 0.18),
		hover = a(text, 0.05),
		pressed = a(text, pick(0.09, 0.08)),
		["selection.item"] = a(text, pick(0.1, 0.07)),
		["zeron.edge"] = a(text, pick(0.05, 0.18)),
		["zeron.well.edge"] = a(text, pick(0.09, 0.07)),
		accent = fill.accent,
		["accent.hover"] = M.mix(fill.accent, pick(WHITE, BLACK), pick(0.12, 0.1)),
		["accent.text"] = M.on(fill.accent),
		["zeron.accent.active"] = M.mix(fill.accent, BLACK, 0.15),
		["zeron.accents.default"] = fill.accent,
		selection = pick("alpha({accent}, 0.35)", "alpha({accent}, 0.24)"),
		["focus.ring"] = "alpha({accent}, 0.6)",
		danger = fill.danger,
		warning = fill.warning,
		success = fill.success,
		info = fill.info,
		["zeron.selected.bg"] = pick(a(text, 0.11), a(card, 0.92)),
		["zeron.selected.ring"] = a(text, pick(0.08, 0.2)),
		["zeron.selected.flat.bg"] = a(text, pick(0.14, 0.07)),
		["zeron.segmented.thumb"] = pick(a(text, 0.14), a(card, 0.55)),
		["zeron.menu.tint"] = a(shell, pick(0.65, 0.45)),
		["zeron.menu.solid"] = menu,
		["zeron.menu.selected"] = a(text, pick(0.09, 0.06)),
		["zeron.composer.tint"] = pick(a(shell, 0.35), a(card, 0.55)),
		["zeron.composer.solid"] = pick(M.mix(card, raised, 0.18), card),
		["zeron.composer.edge"] = a(text, pick(0.09, 0.12)),
		["zeron.island.tint"] = a(menu, pick(0.75, 0.45)),
		["zeron.panel.tint"] = a(bg, 0.4),
		["zeron.field.glass"] = pick(a(text, 0.06), a(card, 0.35)),
		["zeron.field.glass_hover"] = pick(a(text, 0.1), a(card, 0.8)),
		["zeron.sidebar.tint"] = a(text, 0.05),
		["zeron.tab.selected"] = a(text, 0.1),
		["zeron.tab.hover"] = a(text, 0.06),
		["zeron.settings.tint"] = a(text, 0.045),
		["zeron.settings.note"] = a(text, 0.035),
		["zeron.settings.comment"] = a(text, 0.05),
		["zeron.bar.ink"] = muted,
		["zeron.bar.hover"] = a(text, pick(0.11, 0.06)),
		["zeron.bar.pressed"] = a(text, pick(0.16, 0.1)),
		["caption.pressed"] = a(text, pick(0.08, 0.04)),
		["zeron.primary.bg"] = text,
		["zeron.primary.hover"] = M.mix(text, pick(WHITE, BLACK), 0.15),
		["zeron.primary.active"] = M.mix(text, pick(BLACK, WHITE), 0.12),
		["zeron.primary.text"] = bg,
		["zeron.secondary.bg"] = a(text, pick(0.08, 0.05)),
		["zeron.secondary.hover"] = a(text, pick(0.12, 0.08)),
		["zeron.secondary.active"] = a(text, pick(0.16, 0.11)),
		["zeron.destructive.bg"] = fill.danger,
		["zeron.destructive.hover"] = M.mix(fill.danger, pick(WHITE, BLACK), 0.1),
		["zeron.destructive.active"] = M.mix(fill.danger, BLACK, 0.15),
		["zeron.destructive.text"] = M.on(fill.danger),
		["zeron.switch.track"] = a(text, pick(0.14, 0.09)),
		["zeron.field.edge"] = a(text, pick(0.08, 0.12)),
		["zeron.field.edge_hover"] = a(text, pick(0.15, 0.22)),
		["zeron.check.edge"] = a(text, 0.22),
		["zeron.lightbox.scrim"] = pick(a(M.mix(shell, BLACK, 0.4), 0.88), a(bg, 0.92)),
		["zeron.diff.added"] = ink.success,
		["zeron.diff.removed"] = ink.danger,
		["zeron.git.modified"] = ink.warning,
		["zeron.git.added"] = ink.success,
		["zeron.git.untracked"] = ink.success,
		["zeron.git.renamed"] = ink.accent,
		["zeron.git.deleted"] = ink.danger,
		["zeron.git.conflict"] = ink.danger,
		["zeron.pr.open"] = ink.success,
		["zeron.pr.merged"] = ink.accent,
		["zeron.pr.closed"] = ink.danger,
		["zeron.pr.draft"] = faint,
		["zeron.review.approved"] = ink.success,
		["zeron.review.changes"] = ink.danger,
		["zeron.review.pending"] = ink.warning,
		["zeron.checks.passing"] = ink.success,
		["zeron.checks.failing"] = ink.danger,
		["zeron.checks.running"] = ink.warning,
		["zeron.syntax.text"] = text,
		["zeron.syntax.quote"] = muted,
		["zeron.syntax.meta"] = muted,
		["zeron.syntax.inserted"] = ink.success,
		["zeron.syntax.deleted"] = ink.danger,
	}
	if not dark then
		out["zeron.field.bg"] = a(card, 0.6)
		out["zeron.field.hover"] = a(card, 0.8)
		out["zeron.check.bg"] = a(card, 0.8)
	end
	for tone, c in fill do
		out[`zeron.tone.{tone}.ink`] = ink[tone]
		out[`zeron.tone.{tone}.wash`] = a(c, pick(0.14, 0.1))
		out[`zeron.tone.{tone}.edge`] = a(c, pick(0.3, 0.26))
	end
	for state, tone in STATUS do
		out[`zeron.status.{state}`] = ink[tone]
		out[`zeron.status.dot.{state}`] = ink[tone]
	end
	for i, names in SYNTAX do
		local color = p.syntax[i]
		if color and #names > 0 then
			local min = if QUIET[i] then 3 else 4.5
			local legible = ensure(`zeron.syntax.{names[1]}`, color, code, min)
			for _, name in names do
				out[`zeron.syntax.{name}`] = legible
			end
		end
	end
	for name, i in SERIES do
		local color = ansi[if dark then i + 8 else i]
		if color then
			out[`zeron.visual.series.{name}`] = ensure(`zeron.visual.series.{name}`, color, { bg }, 3)
		end
	end
	terminal(out, p, dark, surfaces, card, text, fill.accent, ensure)
	return out, fixes
end

M.scheme = { dark = "theme-dark", light = "theme-light" }

function M.slots(own: Family?): Slots
	local chosen = M.library():get().chosen or {}
	local out: { [string]: Palette? } = {}
	for _, kind in { "light", "dark" } do
		local p = M.find(chosen[kind])
		if p and p.kind ~= kind then
			p = nil
		end
		if not p and type(own) == "table" and type((own :: any)[kind]) == "table" then
			p = (own :: any)[kind]
		end
		out[kind] = p
	end
	return out :: any
end

local function signature(p: { [string]: any }?): string
	if not p then
		return ""
	end
	local parts = {}
	for k, v in p :: any do
		local said = tostring(v)
		if type(v) == "table" then
			local items = {}
			for _, x in v do
				table.insert(items, tostring(x))
			end
			said = table.concat(items, ",")
		end
		table.insert(parts, `{k}={said}`)
	end
	table.sort(parts)
	return table.concat(parts, ";")
end

local SHADOW = { x = true, y = true, blur = true, spread = true, color = true }

local function group(v: any): boolean
	if type(v) ~= "table" or next(v) == nil or v[1] ~= nil then
		return false
	end
	if v.x == nil and v.y == nil then
		return true
	end
	for k in v do
		if not SHADOW[k] then
			return true
		end
	end
	return false
end

local function flatten(into: { [string]: any }, prefix: string, tokens: { [any]: any })
	for k, v in tokens do
		if type(k) == "string" then
			local name = if prefix == "" then k else `{prefix}.{k}`
			if group(v) then
				flatten(into, name, v)
			else
				into[name] = v
			end
		end
	end
end

function M.template_tokens(own: any): { [string]: any }?
	if type(own) ~= "table" or type(own.tokens) ~= "table" then
		return nil
	end
	local out: { [string]: any } = {}
	flatten(out, "", own.tokens)
	return if next(out) ~= nil then out else nil
end

local worn: { [string]: string } = {}

function M.wear(slots: Slots?, extra: { [string]: any }?): { dark: string, light: string }
	for _, kind: any in { "dark", "light" } do
		local p = if slots then (slots :: any)[kind] :: Palette? else nil
		if slots and p == nil then
			p = M.find(`zeron-{kind}`)
		end
		local said = `{signature(p)}|{signature(extra)}`
		if worn[kind] ~= said then
			worn[kind] = said
			local tokens = nil
			if p then
				local own = table.clone(p)
				own.kind = kind
				tokens = M.tokens(own)
			end
			local spec = {
				name = (M.scheme :: any)[kind],
				type = kind,
				extends = `zeron-{kind}`,
				tokens = tokens,
			}
			if extra then
				local merged = if tokens then table.clone(tokens) else {}
				for k, v in extra do
					merged[k] = v
				end
				local with = table.clone(spec)
				with.tokens = merged
				if not pcall(ui.theme.register, with) then
					ui.theme.register(spec)
				end
			else
				ui.theme.register(spec)
			end
		end
	end
	return { dark = M.scheme.dark, light = M.scheme.light }
end

return M
