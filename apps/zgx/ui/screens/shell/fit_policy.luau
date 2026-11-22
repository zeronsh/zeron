-- Zeron's panel fit, the policy alone (no state): its widths and which columns a window has room for.

local M = {}

M.SIDEBAR_MIN, M.SIDEBAR_MAX, M.SIDEBAR_DEFAULT = 242, 400, 272
M.FILES_PANEL_MIN, M.FILES_PANEL_DEFAULT, M.FILES_PANEL_MAX = 220, 286, 440
M.RIGHT_PANE_MIN, M.RIGHT_PANE_DEFAULT = 360, 520
M.CHAT_PANEL_MIN = 300
M.PANE_MIN = 288
-- What stands round a split's panes beside the sidebar and the panel: the window's
-- edge each side (`sizes.FRAME.edge`) and the gaps after the sidebar and before
-- the panel (`zeron.inset.gap`). (Read where there's a theme: the policy alone,
-- under test, has none.)
local theme = if ui ~= nil then ui.theme else nil
local CARD_GAP = (if theme then theme.get("zeron.inset.gap") :: number? else nil) or 4
M.PAGE_EDGES = 2 * require("@ds/sizes").FRAME.edge + 2 * CARD_GAP

export type Column = { open: boolean, at: number }
export type Fit = { sidebar: boolean, right: boolean, files: boolean, sidebar_limit: number }

function M.page_floor(across: number, gap: number): number
	if across <= 1 then
		return M.CHAT_PANEL_MIN
	end
	return M.PAGE_EDGES + across * M.PANE_MIN + (across - 1) * gap
end

function M.page_comfort(page_floor: number): number
	if page_floor <= M.CHAT_PANEL_MIN then
		return page_floor
	end
	local across = math.round((page_floor - M.PAGE_EDGES) / M.PANE_MIN - 0.02)
	return page_floor + across * (M.RIGHT_PANE_MIN - M.PANE_MIN)
end

function M.panes_fit(viewport: number, page_floor: number, sidebar: number, panel: number): boolean
	return page_floor + sidebar + panel <= viewport
end

function M.panels(
	viewport: number,
	sidebar_width: number,
	sidebar: Column,
	right: Column,
	files: Column,
	expanded: boolean,
	files_min: number?
): Fit
	local FILES = files_min or M.FILES_PANEL_MIN
	local names = { "sidebar", "right", "files" }
	local open = { sidebar.open, right.open, files.open }
	local at = { sidebar.at, right.at, files.at }
	viewport = math.max(viewport, 0)
	local narrow_takeover = expanded and right.open and viewport < M.CHAT_PANEL_MIN + M.RIGHT_PANE_MIN
	if narrow_takeover then
		open[1], open[3] = false, false
	end
	while true do
		local chat_floor = if open[2] and narrow_takeover then 0 else M.CHAT_PANEL_MIN
		local minimum = chat_floor
			+ (if open[1] then M.SIDEBAR_MIN else 0)
			+ (if open[2] then M.RIGHT_PANE_MIN else 0)
			+ (if open[3] then FILES else 0)
		if minimum <= viewport then
			return {
				sidebar = open[1],
				right = open[2],
				files = open[3],
				sidebar_limit = if open[1]
					then math.min(
						viewport
							- chat_floor
							- (if open[2] then M.RIGHT_PANE_MIN else 0)
							- (if open[3] then FILES else 0),
						sidebar_width
					)
					else 0,
			}
		end
		local victim: number? = nil
		local best: { number }? = nil
		for i = 1, 3 do
			if open[i] then
				local key = { if expanded and names[i] == "right" then 1 else 0, at[i] }
				if best == nil or key[1] < best[1] or (key[1] == best[1] and key[2] < best[2]) then
					victim, best = i, key
				end
			end
		end
		if victim == nil then
			return { sidebar = false, right = false, files = false, sidebar_limit = 0 }
		end
		open[victim] = false
	end
end

function M.content_split(available: number, page_floor: number?): number
	return math.min(math.max(available / 2, M.RIGHT_PANE_MIN), math.max(available - (page_floor or M.CHAT_PANEL_MIN), M.RIGHT_PANE_MIN))
end

function M.panel_room(viewport: number, sidebar: number, tree: number, page_floor: number): number
	return math.max(viewport - sidebar - tree - page_floor, M.RIGHT_PANE_MIN - tree)
end

function M.right_pane_max_width(viewport: number, sidebar: number, chat_floor: number): number
	return math.max(viewport - sidebar - chat_floor, 0)
end

function M.right_pane_takeover_width(viewport: number, sidebar: number): number
	return math.max(viewport - sidebar, 0)
end

return M
