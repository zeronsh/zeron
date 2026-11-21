-- Checkboxes' states: alone, labelled and described, each off, on, mixed
-- and disabled; then a radio's, off, on and disabled. The checkboxes are
-- held where they are; a radio takes a click.
local ds = require("@ds")
local specimen = require("@styleguide/doc/specimen")

local function always(v: boolean): () -> boolean
	return function()
		return v
	end
end

local KINDS: { { label: string, name: string?, text: string?, description: string?, h: number? } } = {
	{ label = "alone", name = "Stage ds/badge.luau" },
	{ label = "with a label", text = "Sign commits" },
	{ label = "with a description", text = "Sign commits", description = "With this device's SSH key.", h = 72 },
}

return function(): { Child }
	local boxes: { any } = {}
	for _, kind in KINDS do
		local function box(on: boolean, mixed: boolean, disabled: boolean): Node
			return ds.Checkbox {
				value = always(on),
				mixed = always(mixed),
				label = kind.text,
				description = kind.description,
				name = kind.name,
				disabled = disabled,
			}
		end
		table.insert(boxes, {
			label = kind.label,
			h = kind.h,
			cells = {
				box(false, false, false),
				box(true, false, false),
				box(false, true, false),
				box(false, false, true),
				box(true, false, true),
				box(false, true, true),
			},
		})
	end

	-- A one-option group: chosen while its state holds the option's value.
	local function radio(key: string, chosen: boolean, option: { [string]: any }): Node
		option.value = "squash"
		return ds.RadioGroup {
			value = ui.state(`sg_checkbox_radio_{key}`, if chosen then "squash" else "merge"),
			label = "Merge strategy",
			options = { option :: any },
		}
	end
	local function radios(key: string, words: { [string]: any }): { Child }
		local function o(disabled: boolean): { [string]: any }
			local t = table.clone(words)
			t.disabled = disabled
			return t
		end
		return {
			radio(`{key}_off`, false, o(false)),
			radio(`{key}_on`, true, o(false)),
			radio(`{key}_off_disabled`, false, o(true)),
			radio(`{key}_on_disabled`, true, o(true)),
		}
	end

	return {
		specimen.Set {
			specimen.Matrix {
				columns = { "off", "on", "mixed", "disabled", "on, disabled", "mixed, disabled" },
				rows = boxes,
				cell_w = 180,
			},
		},
		specimen.Set {
			specimen.Matrix {
				columns = { "off", "on", "disabled", "on, disabled" },
				rows = {
					{ label = "radio", cells = radios("plain", { label = "Squash and merge" }) },
					{
						label = "with a description",
						h = 72,
						cells = radios(
							"described",
							{ label = "Squash and merge", description = "One commit on the base branch." }
						),
					},
				},
				cell_w = 200,
			},
		},
	}
end
