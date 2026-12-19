local ds = require("@ds")
local Onboarding = ds.Onboarding
local auth = require("@account/auth")
local state = require("./state")
local actions = require("./actions")

export type Props = { step: number?, count: number?, on_back: () -> (), on_continue: () -> () }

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
			title = ui.t("onboarding.appearance.title") :: any,
			body = ui.t("onboarding.appearance.body") :: any,
			ds.AppearancePicker {
				scheme = state.appearance :: any,
				frosted = ds.material.frosted,
				accent = ds.look.accent,
			},
		},
	}
end
