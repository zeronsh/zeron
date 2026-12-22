-- The Designs page's own tab on the top bar, before the chats' (session_tabs):
-- it puts itself there when Designs is opened and stays while chats come and
-- go, until it's closed. And the page's list of designs beside an open board:
-- closed by the × at its corner, which leaves the board alone, and shown again
-- by the board's own button or by Designs in the sidebar.

local ds = require("@ds")
local control = require("@ds/control")
local locale = require("@ds/locale")
local ContextMenu = require("@ds/context_menu")
local TabStrip = require("@ds/tab_strip")
local Board = require("@app/screens/panel/board")
local state = require("@app/screens/panel/state")
local route = require("@app/screens/shell/route")
local view = require("@app/screens/shell/view")

local M = {}

local TAB_H, SLOT, TILE = 28, 20, 20

-- On the top bar until closed, across launches.
M.pinned = ui.persist("shell_designs_tab", false)

local function is_page(page: any): boolean
	return page ~= nil and page.plugin == Board.PAGE.plugin and (page.id or page.page) == Board.PAGE.id
end

-- (`current`, not `page`, which keeps its value behind Settings.)
local function showing(peek: boolean?): boolean
	local c: any = if peek then route.current:peek() else route.current:get()
	return c.name == "plugin" and is_page(c)
end

ui.effect(function()
	if showing() and not M.pinned:peek() then
		M.pinned:set(true)
	end
end)

-- Its board's last tab closed: nothing to show alone, so the list is back.
ui.effect(function()
	if is_page(route.page:get()) and #state.of(Board.PAGE_KEY).tabs == 0 and view.expanded:get() then
		view.toggle_expanded()
	end
end)

function M.shown(): boolean
	return M.pinned:get() and Board.available()
end

-- The room it takes, with the gap after it.
local width = ui.state("shell_designs_tab_width", 0)
function M.room(): number
	if not M.shown() then
		return 0
	end
	return width:get() + ((ui.theme.get("zeron.space.hair") :: number?) or 2)
end

-- Where closing it goes while it shows: the chat last looked at, that
-- session_tabs says, or a new one.
M.after = nil :: (() -> string?)?

function M.close()
	local was_showing = showing(true)
	M.pinned:set(false)
	if was_showing then
		local id = if M.after then M.after() else nil
		if id then
			route.open_session(id)
		else
			route.new_chat()
		end
	end
end

function M.close_showing(): boolean
	if not showing(true) or not M.pinned:peek() then
		return false
	end
	M.close()
	return true
end

-- Designs chosen in the sidebar: the list, if it was closed.
function M.show_list(page: any)
	if is_page(page) and view.expanded_panels:peek()[Board.PAGE_KEY] then
		view.expanded_panels:set_key(Board.PAGE_KEY, nil)
	end
end

-- The × on the list, while a board shows beside it.
function M.CloseList(): Node
	return ui.show(function(): boolean
		return is_page(route.page:get()) and view.files:get() and not view.expanded:get() and Board.board_open(Board.PAGE_KEY)
	end, ui.div {
		id = "designs-close-list",
		absolute = true,
		top = 8,
		right = 8,
		pointer_events = "auto",
		ds.IconButton {
			icon = "close",
			label = ui.t("shell.designs.close_list") :: any,
			tooltip = locale.s("shell.designs.close_list"),
			tooltip_side = "bottom",
			size = "sm",
			tone = "quiet",
			on_click = function()
				if not view.expanded:peek() then
					view.toggle_expanded()
				end
			end,
		},
	})
end

local Tab = ui.component(function(): Node
	local hovered = ui.use_state(false)
	local function active(): boolean
		return showing()
	end
	local function open()
		route.plugin_page(Board.PAGE.plugin, Board.PAGE.id)
	end
	return ContextMenu {
		label = ui.t("panel.tab.actions"),
		ring = "$radius.lg",
		shrink = 0,
		items = function(): { any }
			return {
				{ label = ui.t("panel.tab.close"):get(), icon = "close-thin", on_select = M.close },
			}
		end,
		ui.row {
			id = "designs-tab",
			role = "tab",
			label = ui.t("shell.designs.title") :: any,
			selected = active,
			on_resize = function(size: { w: number, h: number })
				if math.abs(size.w - width:peek()) > 0.5 then
					width:set(size.w)
				end
			end,
			h = TAB_H,
			shrink = 0,
			pl = ui.raw(4, "as far in as the tile is from its top"),
			pr = ui.raw(4, "the tab's inset"),
			gap = "$zeron.space.tight",
			items = "center",
			rounded = "$radius.lg",
			cursor = "pointer",
			relative = true,
			bg = function(): string
				return if active() then "$zeron.selected.flat.bg" else "#00000000"
			end,
			active = { bg = "$pressed" },
			color = function(): string
				return if active() or hovered:get() then "$text.primary" else "$text.secondary"
			end,
			on_hover = function(inside: boolean)
				hovered:set(inside)
			end,
			on_click = open,
			on_aux_click = function(e: any)
				if e.button == "middle" then
					M.close()
				else
					route.aux_click(e)
				end
			end,
			focus = control.ring,
			TabStrip.Wash(function(): boolean
				return hovered:get() and not active()
			end),
			ds.Tile { size = TILE, inside = ds.Icon { name = "palette", size = 14 } },
			ds.FadeText {
				ui.t("shell.designs.title") :: any,
				min_w = 0,
				text_size = "$font.size.sm",
				weight = "$font.weight.medium",
			},
			ui.row {
				w = SLOT,
				h = SLOT,
				shrink = 0,
				items = "center",
				justify = "center",
				ui.show(function(): boolean
					return hovered:get()
				end, ds.IconButton {
					label = ui.t("panel.tab.close"),
					tooltip = false,
					size = "sm",
					tone = "quiet",
					w = SLOT,
					h = SLOT,
					rounded = "$radius.sm",
					on_click = M.close,
					ds.Icon { name = "close", size = 12 },
				}),
			},
		},
	}
end)

function M.Tab(): Node
	return ui.show(M.shown, ui.row {
		shrink = 0,
		items = "center",
		mr = "$zeron.space.hair",
		Tab {},
	})
end

return M
