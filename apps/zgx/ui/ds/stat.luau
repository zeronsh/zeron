export type Live<T> = T | () -> T
export type Props = {
	value: Live<string>,
	label: Live<string>?,
	delta: Live<string?>?,
	tone: Live<any>?,
	size: string?,
	line: string?,
}

local function read<T>(v: Live<T>?): T?
	if type(v) == "function" then
		return (v :: any)()
	end
	return v :: any
end

return function(props: Props): Node
	local function delta(): string
		local d = read(props.delta)
		return if type(d) == "string" then d else ""
	end
	local function label(): string
		local l = read(props.label)
		return if type(l) == "string" then l else ""
	end
	return ui.column {
		class = "stat",
		gap = "$zeron.space.hair",
		min_w = 0,
		ui.row {
			items = "baseline",
			gap = "$zeron.space.tight",
			min_w = 0,
			ui.text {
				function(): string
					return read(props.value) or ""
				end,
				literal = true,
				tabular = true,
				truncate = true,
				text_size = props.size or "$zeron.visual.text.xxl.size",
				line_height = props.line or "$zeron.visual.text.xxl.line",
				weight = "$font.weight.semibold",
				letter_spacing = -0.3,
				color = function(): any
					local tone = read(props.tone)
					return if tone and delta() == "" then tone else "$text.primary"
				end,
			},
			ui.show(
				function(): boolean
					return delta() ~= ""
				end,
				ui.text {
					delta,
					literal = true,
					tabular = true,
					text_size = "$zeron.visual.text.sm.size",
					line_height = "$zeron.visual.text.sm.line",
					weight = "$font.weight.medium",
					color = function(): any
						return read(props.tone) or "$text.secondary"
					end,
				}
			),
		},
		ui.show(
			function(): boolean
				return label() ~= ""
			end,
			ui.text {
				label,
				literal = true,
				truncate = true,
				text_size = "$zeron.visual.text.sm.size",
				line_height = "$zeron.visual.text.sm.line",
				color = "$text.secondary",
			}
		),
	}
end
