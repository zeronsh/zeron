local ds = require("@ds")
local Onboarding = ds.Onboarding
local auth = require("@account/auth")
local state = require("./state")
local actions = require("./actions")

export type Props = {
	step: number?,
	count: number?,
	on_back: () -> (),
	on_continue: () -> (),
	-- The three choices' states: the app's own settings when left out
	-- (state.appearance, ds.material.frosted, ds.look.accent); a page that
	-- shows the step passes its own, so the app's look stays put.
	scheme: State<string>?,
	frosted: State<boolean>?,
	accent: State<string>?,
}

return function(props: Props): Node
	return Onboarding.Step {
		step = props.step,
		count = props.count,
		back = if state.path:peek() == "signed_in"
			then Onboarding.Quiet {
				label = ui.t("onboarding.appearance.sign_out") :: any,
				on_click = function()
					auth.sign_out(actions.signed_out)
				end,
			}
			else Onboarding.Back { on_click = props.on_back },
		continue = { label = ui.t("common.continue") :: any, on_click = props.on_continue },
		Onboarding.Form {
			wide = true,
			-- A step closer than a form's own room: the three cards and the
			-- two rows under them all but fill setup's window, and at
			-- $space.6 the rows' card was squeezed and cut.
			gap = "$space.3",
			title = ui.t("onboarding.appearance.title") :: any,
			body = ui.t("onboarding.appearance.body") :: any,
			ds.AppearancePicker {
				scheme = (props.scheme or state.appearance) :: any,
				frosted = props.frosted or ds.material.frosted,
				accent = props.accent or ds.look.accent,
			},
		},
	}
end
