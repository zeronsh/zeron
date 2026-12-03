local rows = {}
for i = 1, 200 do
	table.insert(rows, { id = `r{i}`, title = `Row {i}` })
end
local data = ui.state("rows", rows)
local open = ui.state("open", true)
local amount = ui.state("amount", 1)
local mounted = ui.state("mounted", true)
local was = true
ui.effect(function()
	local on = open:get()
	if on == was then
		return
	end
	was = on
	if on then
		mounted:set(true)
	end
	anime.animate(amount, {
		value = if on then 1 else 0,
		duration = 240,
		ease = "out(3)",
		onComplete = function()
			if not open:peek() then
				mounted:set(false)
			end
		end,
	})
end)
local LIST_H = 12 * 32
return ui.column {
	w_full = true,
	ui.show(
		function(): boolean
			return mounted:get()
		end,
		ui.div {
			w_full = true,
			overflow = "hidden",
			h = function(): number
				return math.floor(LIST_H * amount:get() + 0.5)
			end,
			ui.column {
				w_full = true,
				ui.list {
					data = data,
					key = function(r: any): string
						return r.id
					end,
					row = function(_r: any, _i: State<number>, now: State<any>): Node
						return ui.row {
							w_full = true,
							h = 30,
							ui.row {
								w_full = true,
								h_full = true,
								ui.text { function(): string
									return now:get().title
								end },
							},
						}
					end,
					height = 32,
					w_full = true,
					h = LIST_H,
				},
			},
		}
	),
}
