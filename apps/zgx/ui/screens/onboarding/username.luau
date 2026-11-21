local ds = require("@ds")
local Onboarding = ds.Onboarding
local api = require("@account/api")
local state = require("./state")

export type Props = {
	step: number?,
	count: number?,
	on_back: () -> (),
	on_not_now: () -> (),
	on_claimed: (card: api.Card) -> (),
	on_signed_out: () -> (),
	on_has_one: () -> (),
	-- The name its field opens with (empty by default).
	opens_with: string?,
}

local REST = 400

return function(props: Props): Node
	local typed = ui.use_state(props.opens_with or "")
	-- What the address line says: a problem (empty, invalid, start, short,
	-- long), or "checking", "available", "taken", "reserved", "unknown"
	-- (Zeron couldn't be asked).
	local check = ui.use_state("empty")
	local saving = ui.use_state(false)
	local failed = ui.use_state(nil :: string?)
	-- Whether the account has one is asked at sign-in, but the answer can
	-- come after this step opens (or not at all): asked again here. Until
	-- it's known the step stands whole, its line saying it's checking and
	-- its way on waiting.
	-- (Asked once a visit: a hot reload doesn't ask again, the answer kept.)
	local known = {
		get = function(_): boolean
			return state.answered("username")
		end,
	}
	local here = true
	ui.on_cleanup(function()
		here = false
	end)
	state.ask_until_answered("username", function()
		api.username():after(function(name: string?)
			if not here then
				return
			end
			state.answer("username")
			if name then
				props.on_has_one()
			end
		end, function(err: any)
			if not here then
				return
			end
			if err.message == "signed_out" then
				props.on_signed_out()
			else
				state.answer("username")
			end
		end)
	end)

	local function handle(): string
		return api.normalise(typed:get())
	end

	local asked = 0
	ui.effect(function()
		local u = api.normalise(typed:get())
		asked += 1
		local mine = asked
		local why = api.problem(u)
		if why then
			check:set(why)
			return
		end
		check:set("checking")
		ui.after(REST, function()
			if mine ~= asked or not here then
				return
			end
			api.check(u):after(function(answer: api.Check)
				if mine == asked and here then
					check:set(if answer.available then "available" else answer.reason or "taken")
				end
			end, function(err: any)
				if mine ~= asked or not here then
					return
				end
				if err.message == "signed_out" then
					props.on_signed_out()
				else
					check:set("unknown")
				end
			end)
		end)
	end)

	local function claim()
		if saving:peek() then
			return
		end
		local u = handle()
		saving:set(true)
		failed:set(nil)
		api.claim(u):after(function(card: api.Card)
			saving:set(false)
			props.on_claimed(card)
		end, function(err: any)
			saving:set(false)
			local word = err.message
			if word == "taken" or word == "reserved" or word == "invalid" then
				check:set(if word == "invalid" then "invalid" else word)
			elseif word == "already_claimed" then
				props.on_has_one()
			elseif word == "signed_out" then
				props.on_signed_out()
			else
				failed:set(word)
			end
		end)
	end

	local function free(): boolean
		return check:get() == "available"
	end

	-- What the address line says at its end, one at a time: while it isn't
	-- known, that it's checking; then the check's word.
	local address = ds.AddressLine {
		prefix = "zeron.sh/c/",
		value = handle,
		status = function(): string
			if not known:get() then
				return "checking"
			end
			local c = check:get()
			return if c == "available" then "free" else c
		end,
		notes = {
			{ kind = "reserved", icon = "close-circle", label = ui.t("onboarding.username.reserved"), ink = "$zeron.tone.danger.ink", bad = true },
			{ kind = "invalid", icon = "info-circle", label = ui.t("onboarding.username.invalid"), ink = "$zeron.tone.danger.ink", bad = true },
			{ kind = "start", icon = "info-circle", label = ui.t("onboarding.username.start"), ink = "$zeron.tone.danger.ink", bad = true },
			{ kind = "short", label = ui.t("onboarding.username.short", { n = api.MIN }), ink = "$text.tertiary" },
			{ kind = "long", label = ui.t("onboarding.username.long", { n = api.MAX }), ink = "$text.tertiary" },
			{ kind = "unknown", icon = "info-circle", label = ui.t("onboarding.username.unknown"), ink = "$text.tertiary" },
		},
	}

	return Onboarding.Step {
		step = props.step,
		count = props.count,
		back = if state.welcome then nil else Onboarding.Back { on_click = props.on_back },
		aside = if state.welcome
			then Onboarding.Quiet { label = ui.t("onboarding.not_now") :: any, on_click = props.on_not_now }
			else nil,
		continue = {
			label = function()
				return if saving:get()
					then ui.t("onboarding.username.saving"):get()
					elseif failed:get() then ui.t("onboarding.try_again"):get()
					else ui.t("common.continue"):get()
			end,
			disabled = function()
				return saving:get() or not known:get() or not free()
			end,
			on_click = claim,
		},
		Onboarding.Form {
			title = ui.t("onboarding.username.title") :: any,
			body_lines = 2,
			body = function()
				local word = failed:get()
				return if word
					then ui.t("onboarding.username.failed", { name = handle(), says = api.says(word) }):get()
					else ui.t("onboarding.username.body"):get()
			end,
			tone = function()
				return if failed:get() then "$zeron.tone.danger.ink" else "$text.secondary"
			end,
			ui.column {
				w_full = true,
				gap = "$space.2",
				ds.TextField {
					value = typed,
					name = ui.t("onboarding.username.field") :: any,
					placeholder = ui.t("onboarding.username.placeholder") :: any,
					size = "lg",
					w_full = true,
					autofocus = true,
					on_key = function(e)
						if e.key == "Enter" and check:peek() == "available" and not saving:peek() then
							claim()
							return true
						end
						return nil
					end,
				},
				address,
			},
		},
	}
end
