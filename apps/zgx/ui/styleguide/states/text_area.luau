-- Multi-line fields' states: each size empty, filled, wrong and disabled;
-- then a commit message's subject under, past and over its limits, and a
-- body line too long.
local ds = require("@ds")
local specimen = require("@styleguide/doc/specimen")

-- Each cell its own text, so typing in one leaves the others.
local function text(key: string, v: string): State<string>
	return ui.state(`sg_text_area_{key}`, v)
end

local SIZES = { "sm", "md", "lg" }
local NOTES = "Run the tests before pushing.\nThe styleguide build is slow on a cold target."

local function required(value: State<string>): () -> string?
	return function()
		return if value:get() == "" then "A description is required." else nil
	end
end

return function(): { Child }
	local sizes: { any } = {}
	for _, size in SIZES do
		local s = size :: any
		local invalid = text(`{size}_invalid`, "")
		table.insert(sizes, {
			label = size,
			h = 120,
			cells = {
				ds.TextArea {
					value = text(`{size}_empty`, ""),
					size = s,
					rows = 2,
					max_rows = 4,
					placeholder = "Anything the agent should know…",
					w_full = true,
				},
				ds.TextArea {
					value = text(`{size}_filled`, NOTES),
					size = s,
					rows = 2,
					max_rows = 4,
					name = "Notes",
					w_full = true,
				},
				ds.TextArea {
					value = invalid,
					size = s,
					rows = 2,
					max_rows = 4,
					name = "Description",
					error = required(invalid),
					w_full = true,
				},
				ds.TextArea {
					value = text(`{size}_disabled`, NOTES),
					size = s,
					rows = 2,
					max_rows = 4,
					name = "Notes",
					disabled = true,
					w_full = true,
				},
			},
		})
	end

	local function commit(key: string, v: string): Node
		return ds.TextArea {
			value = text(`commit_{key}`, v),
			name = "Commit message",
			placeholder = "Summary of the change",
			subject = { soft = 50, max = 72 },
			rows = 2,
			max_rows = 4,
			w_full = true,
		}
	end

	return {
		specimen.Set {
			specimen.Matrix { columns = { "empty", "filled", "invalid", "disabled" }, rows = sizes, cell_w = 220 },
		},
		specimen.Set {
			specimen.Matrix {
				columns = { "under 50", "past 50", "past 72", "a long body line" },
				rows = {
					{
						label = "subject, 50 and 72",
						h = 128,
						cells = {
							commit("under", "Hold the composer's draft across reloads"),
							commit("soft", "Hold the composer's draft across reloads and lane switches"),
							commit(
								"max",
								"Hold the composer's draft across reloads, lane switches and the session restore"
							),
							commit(
								"body",
								"Hold the composer's draft\n\nA reload built the composer again from nothing, and the draft went with it every time."
							),
						},
					},
				},
				cell_w = 260,
			},
		},
	}
end
