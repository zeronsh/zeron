local Kbd = require("@self/kbd")
local TextField = require("@self/text_field")
local control = require("@self/control")
local locale = require("@self/locale")
local Text = require("@self/text")

export type Props = {
	value: State<string>,
	placeholder: (string | Message)?,
	shortcut: string?,
	results: (() -> number)?,
	size: control.Size?,
	shape: ("rounded" | "pill")?,
	quiet: boolean?,
	pl: number?,
	name: (string | Message)?,
	autofocus: boolean?,
	on_key: ((e: any) -> boolean?)?,
	on_commit: ((text: string) -> ())?,
	w: number?,
	w_full: boolean?,
	grow: number?,
	-- Out of reach (a value, a state or a function): TextField's, dimmed
	-- to `$zeron.disabled`, no input.
	disabled: (boolean | State<boolean> | () -> boolean)?,
	-- Held in its hover or focused face, for the styleguide (TextField's).
	pin: ("hover" | "focus")?,
}

return function(props: Props): Node
	local value = props.value
	local size = props.size or "md"
	local trailing: Node? = nil
	if props.shortcut or props.results then
		trailing = ui.row {
			gap = "$space.1",
			items = "center",
			pr = "$space.1",
			if props.results
				then ui.show(function()
					return value:get() ~= ""
				end, Text {
					function()
						local n = (props.results :: () -> number)()
						return locale.s("ds.search_field.results", { n = n, count = tostring(n) })
					end,
					style = "footnote",
					tone = "tertiary",
					tabular = true,
				})
				else nil,
			if props.shortcut
				then ui.show(function()
					return value:get() == ""
				end, Kbd { keys = props.shortcut, tone = "quiet" })
				else nil,
		}
	end
	return TextField {
		value = value,
		placeholder = props.placeholder or locale.t("common.search"),
		name = props.name or locale.t("common.search"),
		icon = "search",
		clearable = true,
		escape_clears = true,
		inputmode = "search",
		trailing = trailing,
		size = size,
		rounded = if props.shape == "pill" then "$radius.full" else nil,
		quiet = props.quiet,
		pin = props.pin,
		pl = props.pl,
		autofocus = props.autofocus,
		on_key = props.on_key,
		on_commit = props.on_commit,
		w = props.w,
		w_full = props.w_full,
		grow = props.grow,
		disabled = props.disabled :: any,
	}
end
