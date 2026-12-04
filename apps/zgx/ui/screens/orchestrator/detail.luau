-- What opens in an orchestrator's side panel in place of its tabs: a card,
-- as the board's own detail of it (ds/orch_board_detail's Card, with Back).
-- (A crew thread opens its chat, never a page here.)
--
--   Detail { of = function() return { item = id } end,
--     board = board props (screens/orchestrator/tasks' board_props),
--     on_back = fn }

local BoardDetail = require("@ds/orch_board_detail")

local M = {}

export type Props = {
	of: () -> { item: string? }?,
	-- The board's props (ds/orch_board_ctx): a card's detail is the
	-- board's own (ds/orch_board_detail's Card).
	board: { [string]: any },
	on_back: () -> (),
}

function M.Detail(props: Props): Node
	local board: { [string]: any } = table.clone(props.board)
	-- (Back leaves the card as it is; the board's `on_close` stays Mark
	-- done and Drop.)
	board.on_back = props.on_back
	board.card = function(): string?
		local d = props.of()
		return d and d.item
	end
	board.back = true
	board.flat = true
	return ui.scroll {
		id = "orch-detail",
		w_full = true,
		grow = 1,
		min_h = 0,
		fade = { 12, 12 },
		fade_overflow = true,
		ui.column {
			w_full = true,
			px = "$space.3",
			py = "$space.2",
			BoardDetail.Card(board :: any),
		},
	}
end

return M
