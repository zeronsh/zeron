-- Dropdown triggers' states: each tone with its item chosen, with nothing
-- chosen, with a detail, loading, and folded to its glyph. The panel opens
-- only from its trigger, so its rows are on the Menu page.
local ds = require("@ds")
local specimen = require("@styleguide/doc/specimen")

local TONES = { "filled", "ghost", "chip" }

local PROJECTS: { any } = {
	{ value = "zgx", label = "zgx" },
	{ value = "comet", label = "comet" },
	{ value = "landing", label = "landing" },
}

local chosen = ui.state("sg_dropdown_chosen", "zgx" :: string?)
local nothing = ui.state("sg_dropdown_nothing", nil :: string?)

local function yes(): boolean
	return true
end
local function folded(): number
	return 2
end
local function branch(): string
	return "main"
end

return function(): { Child }
	local rows: { any } = {}
	for _, tone in TONES do
		local t = tone :: any
		local function dropdown(props: { [string]: any }): Node
			local p: { [string]: any } = {
				value = chosen,
				items = PROJECTS,
				tone = t,
				icon = "folder",
				label = "Project",
				placeholder = "No project",
				search = false,
			}
			for k, v in props do
				p[k] = v
			end
			return ds.Dropdown(p :: any)
		end
		table.insert(rows, {
			label = tone,
			cells = {
				dropdown {},
				dropdown { value = nothing },
				dropdown { detail = branch },
				dropdown { loading = yes },
				dropdown { fold = folded },
			},
		})
	end
	return {
		specimen.Set {
			id = "states-dropdown-1",
			specimen.Matrix {
				columns = { "chosen", "nothing chosen", "with a detail", "loading", "glyph alone" },
				rows = rows,
			},
		},
	}
end
