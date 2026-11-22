-- Onboarding: a step at a time in setup's window (ds.Onboarding.Frame),
-- each step its own module with its footer, the numbered ones with their
-- dots. Two ways through (state.PATHS): signed in, the look, the account's
-- name and card, naming its organization and inviting to it, GitHub and
-- the agents; without an
-- account, the look and the agents. Sign-in opens both, and You're all set
-- ends them. A session that was kept starts on the look, an account that
-- already has its username passes over claiming one (its card still
-- shows), and one already in an organization works in it, past naming one
-- (and inviting, unless it's its own).

local motion = require("@ds/motion")
local ds = require("@ds")
local Onboarding = ds.Onboarding
local state = require("@self/state")
local actions = require("@self/actions")
local signin = require("@self/signin")
local auth = require("@account/auth")
local username = require("@self/username")
local card = require("@self/card")
local appearance = require("@self/appearance")
local org = require("@self/org")
local invite = require("@self/invite")
local github = require("@self/github")
local providers = require("@self/providers")
local done = require("@self/done")

local function nav(_step: state.Step): { [string]: any }
	return { on_back = actions.back, on_continue = actions.next }
end

local arrived = ui.shared("onboarding.arrived", true)
local signin_seen = ui.state("signin_seen", false)

local STEPS: { [state.Step]: () -> Node } = {
	signin = function()
		ui.effect(function()
			local s = auth.state:get()
			if s == "signed_out" or s == "waiting" or not arrived:get() then
				signin_seen:set(true)
			end
		end)
		local hidden = ui.computed(function(): boolean
			local s = auth.state:get()
			local shown_once = signin_seen:get() or s == "signed_out" or s == "waiting" or not arrived:get()
			return not shown_once and (s == "restoring" or s == "signed_in")
		end)
		return ui.show(function()
			return not hidden:get()
		end, signin.screen {
			status = state.signin,
			on_create = function()
				actions.start_sign_in("create")
			end,
			on_existing = function()
				actions.start_sign_in("existing")
			end,
			on_cancel = actions.cancel_sign_in,
			says = function()
				return auth.says(auth.failure:get())
			end,
			on_skip = actions.skip_sign_in,
		})
	end,
	appearance = function()
		return appearance(nav("appearance") :: any)
	end,
	username = function()
		local n = nav("username")
		return username {
			step = n.step,
			count = n.count,
			on_back = actions.back,
			on_not_now = actions.finish,
			on_claimed = actions.claimed_username,
			on_has_one = actions.has_username,
			on_signed_out = actions.signed_out,
		}
	end,
	card = function()
		local n = nav("card")
		return card { step = n.step, count = n.count, on_back = actions.back, on_continue = actions.next }
	end,
	org = function()
		return org(nav("org") :: any)
	end,
	invite = function()
		return invite(nav("invite") :: any)
	end,
	github = function()
		return github(nav("github") :: any)
	end,
	providers = function()
		return providers(nav("providers") :: any)
	end,
	done = function()
		return done(nav("done") :: any)
	end,
}


return function(): Node
	local skipped = false
	ui.effect(function()
		if skipped or auth.state:get() ~= "signed_in" or not arrived:get() then
			return
		end
		skipped = true
		ui.after(0, function()
			if state.step:peek() ~= "signin" then
				return
			end
			local s = state.signin:peek()
			if s == "ready" or (s == "waiting" and not actions.asking()) then
				actions.signed_in()
			end
		end)
	end)
	ui.effect(function()
		actions.apply_scheme(state.appearance:get())
	end)
	return Onboarding.Frame {
		opaque = function()
			return not arrived:get()
		end,
		steps = {
			count = function(): number
				local _, count = state.position(state.step:get())
				return count
			end,
			current = function(): number?
				local n = state.position(state.step:get())
				return n
			end,
		},
		ui.presence(state.step, function(s: state.Step)
			local build = STEPS[s] or STEPS.signin
			return build()
		end, {
			w_full = true,
			h_full = true,
			mode = "wait",
			enter = motion.transition({ opacity = { 0, 1 }, y = { 12, 0 }, blur = { 8, 0 }, duration = motion.AMBIENT.page, ease = "outExpo" }),
			exit = motion.transition(motion.timed({ opacity = 0, y = -8 }, "base", "exit")),
		}),
	}
end
