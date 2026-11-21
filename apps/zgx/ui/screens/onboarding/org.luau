local ds = require("@ds")
local Onboarding = ds.Onboarding
local api = require("@account/api")
local state = require("./state")
local actions = require("./actions")

export type Props = {
	step: number?,
	count: number?,
	on_back: () -> (),
	-- The name its field opens with (empty by default).
	opens_with: string?,
}

local MAX = 80

return function(props: Props): Node
	local name = ui.use_state(props.opens_with or "")
	local saving = ui.use_state(false)
	local failed = ui.use_state(nil :: string?)

	-- Already in one (the answer at sign-in came late, or never came): work
	-- in it, and on. Until that's known the step stands whole, its line
	-- saying it's checking and its way on waiting.
	-- (Asked once a visit: a hot reload doesn't ask again, the answer kept.)
	local known = {
		get = function(_): boolean
			return state.answered("orgs")
		end,
	}
	local here = true
	ui.on_cleanup(function()
		here = false
	end)
	state.ask_until_answered("orgs", function()
	api.orgs():after(function(orgs: { api.Org })
		if not here then
			return
		end
		local org = actions.existing_org(orgs)
		if org and not saving:peek() and state.step:peek() == "org" then
			actions.work_in(org)
			actions.next()
		else
			state.answer("orgs")
		end
	end, function(err: any)
		if not here then
			return
		end
		if err.message == "signed_out" then
			actions.signed_out()
		else
			state.answer("orgs")
		end
	end)
	end)

	local function trimmed(): string
		return (string.gsub(name:get(), "^%s*(.-)%s*$", "%1"))
	end

	local function create()
		local n = trimmed()
		if saving:peek() or n == "" then
			return
		end
		saving:set(true)
		failed:set(nil)
		api.create_org(n):after(function(made: { organization_id: string, existing: boolean? })
			if made.existing then
				saving:set(false)
				actions.work_in({ id = made.organization_id, organization_id = made.organization_id, name = n, role = "admin" })
				actions.next()
				return
			end
			api.choose_org(made.organization_id):after(function()
				saving:set(false)
				actions.org_made(made.organization_id, n)
			end, function()
				saving:set(false)
				actions.org_made(made.organization_id, n)
			end)
		end, function(err: any)
			saving:set(false)
			if err.message == "signed_out" then
				actions.signed_out()
			else
				failed:set(err.message)
			end
		end)
	end

	return Onboarding.Step {
		step = props.step,
		count = props.count,
		back = Onboarding.Back { on_click = props.on_back },
		continue = {
			label = function()
				return if saving:get()
					then ui.t("onboarding.org.creating"):get()
					elseif failed:get() then ui.t("onboarding.try_again"):get()
					else ui.t("common.continue"):get()
			end,
			disabled = function()
				local n = trimmed()
				return saving:get() or not known:get() or n == "" or #n > MAX
			end,
			on_click = create,
		},
		Onboarding.Form {
			title = ui.t("onboarding.org.title") :: any,
			body = function()
				return if failed:get()
					then ui.t("onboarding.org.failed", { name = trimmed() }):get()
					else ui.t("onboarding.org.body"):get()
			end,
			tone = function()
				return if failed:get() then "$zeron.tone.danger.ink" else "$text.secondary"
			end,
			ui.column {
				w_full = true,
				gap = "$space.2",
				ds.TextField {
					value = name,
					name = ui.t("onboarding.org.field") :: any,
					placeholder = ui.t("onboarding.org.placeholder") :: any,
					size = "lg",
					w_full = true,
					autofocus = true,
				},
				ds.AddressLine {
					prefix = "zeron.sh/",
					value = function()
						return state.slug(name:get())
					end,
					status = function()
						return if not known:get() then "checking" else ""
					end,
				},
			},
		},
	}
end
