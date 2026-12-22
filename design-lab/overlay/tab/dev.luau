--!strict
-- Design Lab's second window: one Design's editor beside the panel's, for an
-- editor and a reviewer on one device. Opened from the menu ("Design Lab:
-- Open second window", a chooser of recent Designs) or by `M.open(did,
-- name)` (the editor's palette). It shows init.luau's shared source for the
-- Design, held through `hold` while shown, so both views edit one scene and
-- the window listens to nothing of its own but the Designs list.

local ui = require("./pointer").ui
local Look = require("./look")
local Kit = require("./kit")
local States = require("./states")
local Guard = require("./guard")

local M = {}

type Pick = { did: string, name: string? }

-- The window's states, here so `M.open` works from any module that requires
-- this one (init.luau's and lab.luau's requires share it).
local shown = ui.state("lab.window.open", false)
local chosen = ui.state("lab.window.chosen", nil :: Pick?)
-- The chooser shows (over a chosen Design, until Esc or a pick).
local picking = ui.state("lab.window.picking", false)
-- Recent Designs, newest first (the service's order); nil until asked.
local designs = ui.state("lab.window.designs", nil :: { any }?)

local registered = false
local refresh: () -> () = function() end
local toast: (text: string) -> () = function() end
-- The window's content builds as the host opens it. A host that keeps
-- plugins' `ui.window` closed never builds it: say so, don't fail silently.
local live = 0
local OPEN_MS = 1500
local checking = false
local function check_opened()
	if checking then
		return
	end
	checking = true
	ui.after(OPEN_MS, function()
		checking = false
		if shown:peek() and live == 0 then
			shown:set(false)
			toast("Design Lab: this Zeron can't open a second window yet")
		end
	end)
end

function M.open(did: string?, name: string?)
	if type(did) == "string" and did ~= "" then
		chosen:set({ did = did, name = name })
		picking:set(false)
	else
		picking:set(true)
	end
	refresh()
	shown:set(true)
	check_opened()
end

local function name_of(c: Pick): string
	for _, d in designs:peek() or {} do
		if d.did == c.did and type(d.name) == "string" and d.name ~= "" then
			return d.name
		end
	end
	return if c.name and c.name ~= "" then c.name else "Design"
end

-- The chooser: a filter field (focused), the recent Designs under it.
-- ↑ ↓ move, ↩ opens, Esc goes back to the Design shown (or closes).
local function Chooser(L: any, back: Pick?): Node
	return ui.component(function(): Node
	local query = ui.use_state("")
	local hi = ui.use_state(1)
	local rows = ui.computed(function(): { any }
		local q = string.lower(query:get())
		local out = {}
		for _, d in designs:get() or {} do
			local n = if type(d.name) == "string" and d.name ~= "" then d.name else "Design"
			if q == "" or string.find(string.lower(n), q, 1, true) then
				table.insert(out, { did = d.did, name = n })
			end
		end
		return out
	end)
	ui.effect(function()
		query:get()
		hi:set(1)
	end)
	-- The highlighted row's did (rows keep their key across filtering).
	local hi_did = ui.computed(function(): string?
		local list = rows:get()
		local d = list[math.clamp(hi:get(), 1, math.max(#list, 1))]
		return if d then d.did else nil
	end)
	local function pick(d: any)
		chosen:set({ did = d.did, name = d.name })
		picking:set(false)
	end
	local function leave()
		if back then
			picking:set(false)
		else
			shown:set(false)
		end
	end
	local function hint(): string
		local list = designs:get()
		return if list == nil then "Loading…" elseif #list == 0 then "No designs yet" else "No match"
	end
	return ui.column {
		id = "lab-window-chooser",
		w_full = true,
		h_full = true,
		items = "center",
		pt = 56,
		ui.column {
			w = 420,
			max_h = "100%",
			gap = 10,
			ui.row {
				w_full = true,
				items = "center",
				gap = 8,
				ui.text { "Open a design", grow = 1, text_size = 14, weight = 600, color = L.fg, font = Look.UI },
				if back then Kit.button(L, { id = "lab-window-back", label = "Cancel", kind = "ghost", on_click = leave }) else nil,
			},
			ui.input {
				id = "lab-window-filter",
				value = query,
				label = "Search designs",
				placeholder = "Search designs",
				w_full = true,
				h = 32,
				px = 10,
				rounded = 8,
				border = 0,
				bg = L.field,
				focus = { bg = L.field_active, outline = 0 },
				text_size = 13,
				color = L.fg,
				font = Look.UI,
				on_key = function(e: any): boolean
					local list = rows:peek()
					if e.key == "ArrowDown" or e.key == "ArrowUp" then
						if #list > 0 then
							local step = if e.key == "ArrowDown" then 1 else -1
							hi:set((math.clamp(hi:peek(), 1, #list) - 1 + step) % #list + 1)
						end
						return true
					elseif e.key == "Enter" then
						local d = list[math.clamp(hi:peek(), 1, math.max(#list, 1))]
						if d then
							pick(d)
						end
						return true
					elseif e.key == "Escape" then
						leave()
						return true
					end
					return false
				end,
				on_mount = function(el: any)
					local tries = 0
					local function take()
						if el:focus() then
							return
						end
						tries += 1
						if tries < 10 then
							ui.after(16, take)
						end
					end
					take()
				end,
			},
			ui.column {
				id = "lab-window-designs",
				w_full = true,
				gap = 1,
				shrink = 1,
				min_h = 0,
				overflow_y = "auto",
				ui.each(rows, function(d: any): Node
					return ui.button {
						id = `lab-window-design-{d.did}`,
						label = `Open {d.name}`,
						w_full = true,
						h = 32,
						px = 10,
						rounded = 8,
						border = 0,
						items = "center",
						bg = function(): string
							return if hi_did:get() == d.did then L.accent_soft else "#00000000"
						end,
						hover = { bg = L.hover },
						focus = { outline = 0, bg = L.accent_soft },
						on_click = function()
							pick(d)
						end,
						ui.text { d.name, truncate = true, min_w = 0, text_size = 13, weight = 500, color = L.fg, font = Look.UI },
					}
				end, {
					key = function(d: any): string
						return d.did
					end,
				}),
				ui.show(function(): boolean
					return #rows:get() == 0
				end, ui.div {
					px = 10,
					py = 8,
					ui.text { hint, text_size = 12, color = L.muted, font = Look.UI },
				}),
			},
		},
	}
	end)({})
end

function M.register(
	zeron: any,
	Shell: any,
	source_of: (did: string, name: string?) -> (any, any),
	dark: any,
	hold: ((did: string, held: any) -> ())?
)
	if registered then
		return
	end
	registered = true
	toast = function(text: string)
		pcall(zeron.toast, text)
	end
	local service = Guard.service(zeron.service())
	-- (An older init.luau passes no `hold`: keep the source alive while shown.)
	local keep: (did: string, held: any) -> () = hold
		or function(_did: string, held: any)
			if type(held) == "table" then
				held.uses += 1
				ui.on_cleanup(function()
					held.uses -= 1
				end)
			end
		end

	-- Asked while the window shows; never two at once.
	local asking, again = false, false
	refresh = function()
		if asking then
			again = true
			return
		end
		asking = true
		local function settle()
			asking = false
			if again then
				again = false
				refresh()
			end
		end
		service:call("designs", {}):after(function(r: any)
			designs:set(if type(r) == "table" and type(r.designs) == "table" then r.designs else {})
			settle()
		end, function()
			if designs:peek() == nil then
				designs:set({})
			end
			settle()
		end)
	end
	-- One listener for the plugin's life: new, renamed, deleted, imported.
	pcall(function()
		service:on("designs", function()
			if shown:peek() then
				refresh()
			end
		end)
	end)

	ui.command {
		id = "open-window",
		title = "Design Lab: Open second window",
		menu = "Window",
		run = function()
			M.open(nil)
		end,
	}

	local function theme(): string
		return if dark:get() then "dark" else "light"
	end

	-- The Design's editor: the shared source held while shown; loading,
	-- couldn't open, deleted or the Shell, as a panel tab shows it.
	local function Editor(L: any, c: Pick, is_dark: boolean): Node
		return ui.component(function(): Node
		local source, held = source_of(c.did, c.name)
		keep(c.did, held)
		local function choose()
			refresh()
			picking:set(true)
		end
		local function phase(): string
			local s = source.status:get()
			if s == "loading" or s == "deleted" then
				return s
			elseif type(s) == "string" and string.sub(s, 1, 5) == "error" then
				return "error"
			end
			return "ready"
		end
		return ui.column {
			w_full = true,
			h_full = true,
			ui.row {
				id = "lab-window-bar",
				w_full = true,
				h = 36,
				shrink = 0,
				px = 10,
				gap = 8,
				items = "center",
				bg = L.panel_solid,
				border_sides = { 0, 0, 1, 0 },
				border_color = L.border,
				ui.text {
					function(): string
						designs:get()
						return name_of(c)
					end,
					grow = 1,
					min_w = 0,
					truncate = true,
					text_size = 12,
					weight = 500,
					color = L.muted,
					font = Look.UI,
				},
				Kit.button(L, { id = "lab-window-switch", label = "Switch design", icon = "layers", kind = "ghost", h = 26, on_click = choose }),
			},
			ui.presence(phase, function(which: string): Node
				local name = name_of(c)
				if which == "loading" then
					return States.Loading(L, `Opening {name}…`)
				elseif which == "deleted" then
					return States.Deleted(L, { name = name, other = choose })
				elseif which == "error" then
					local why = string.gsub(string.gsub(tostring(source.status:peek()), "^error:?%s*", ""), "%s+$", "")
					return States.Error(L, {
						title = `Couldn't open {name}`,
						body = if why == "" then nil else why,
						retry = function()
							source.status:set("loading")
							source.reload()
						end,
						other = choose,
					})
				end
				return Shell.Shell { source = source, id = `lab-window-{c.did}`, dark = is_dark }
			end, { w_full = true, grow = 1, min_h = 0 }),
		}
		end)({})
	end

	ui.window {
		id = "lab-window",
		title = "Design Lab",
		width = 1280,
		height = 820,
		open = shown,
		ui.column {
			id = "lab-window-root",
			w_full = true,
			h_full = true,
			bg = function(): string
				return Look.of(dark:get()).canvas
			end,
			-- Nothing built while closed: closing lets go of the source.
			ui.presence(function(): string?
				if not shown:get() then
					return nil
				end
				local c = chosen:get()
				if picking:get() or not c then
					return `pick:{theme()}`
				end
				return `edit:{theme()}:{c.did}`
			end, function(key: string): Node
				live += 1
				ui.on_cleanup(function()
					live -= 1
				end)
				local is_dark = string.find(key, ":dark", 1, true) ~= nil
				local L = Look.of(is_dark)
				local c = chosen:peek()
				if string.sub(key, 1, 5) == "pick:" or not c then
					return Chooser(L, c)
				end
				return Editor(L, c, is_dark)
			end, { w_full = true, h_full = true }),
		},
	}
end

return M
