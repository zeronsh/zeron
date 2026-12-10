local M = {}

export type Metrics = { radius: number, inset: number, pad: number, control: number, gap: number, group: number, blur: number }

local function n(token: string, fallback: number): number
	return (ui.theme.get(token) :: number?) or fallback
end

function M.metrics(): Metrics
	return {
		radius = n("zeron.island.radius", 12),
		inset = n("zeron.island.inset", 6),
		pad = n("zeron.island.pad", 4),
		control = n("zeron.island.control", 24),
		gap = n("zeron.island.gap", 2),
		group = n("zeron.island.group", 8),
		blur = n("zeron.island.blur", 20),
	}
end

function M.thickness(): number
	local m = M.metrics()
	return m.control + m.pad * 2
end

function M.glass(props: { [any]: any }): { [any]: any }
	props.rounded = "$zeron.island.radius"
	props.bg = "$zeron.island.tint"
	props.backdrop_blur = "$zeron.island.blur"
	props.shadow = "$zeron.island.shadow"
	-- (Its hairline: glass.style's island's, so an island is one look
	-- whoever draws it.)
	props.border = "$zeron.island.edge"
	props.border_color = "$border.subtle"
	return props
end

return M
