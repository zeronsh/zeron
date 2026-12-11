-- What a turn's foot says while its reply is unfinished: the working word, or, when there's no turn to speak of, why.

local M = {}

local function say(key: string, english: string, args: { [string]: any }?): string
	if (ui :: any) == nil then
		return english
	end
	return ui.t(`chat.turn_state.{key}`, args):get()
end

M.GRACE = 15

export type State = { text: string, spinner: boolean?, step: string?, summary: string? }
export type Turn = {
	streaming: boolean,
	live: boolean,
	started: number?,
	now: number,
	cloud: any?,
	host_unreachable: boolean?,
	host: string?,
	sending: boolean?,
	wake_failed: boolean?,
	held: boolean?,
	setup: boolean?,
	-- When its host last finished a turn without it being interrupted (the sessions list, which arrives before the chat's rows catch up).
	done: number?,
}

local function stage_words(stage: string?): string?
	if stage == "clone" then
		return say("stage_clone", "cloning the repository")
	elseif stage == "branch" then
		return say("stage_branch", "checking out the branch")
	elseif stage and string.find(stage, " ", 1, true) then
		return stage
	end
	return nil
end

local function step(s: any): State?
	local state = s.state
	local up = state == "ready"
	local starting = state == "starting" or state == "provisioning"
	if s.wake_blocked then
		return nil
	end
	local which = if state == "provisioning" or s.unknown then "start" else "wake"
	local function as_step(text: string): State
		return {
			text = text,
			spinner = true,
			step = which,
			summary = if which == "start"
				then say("setup_summary", "Set up the Cloud machine")
				else say("woke_summary", "Woke the Cloud machine"),
		}
	end
	if s.stage == "updating" and (up or starting) then
		return as_step(say("updating", "Updating its Cloud machine…"))
	elseif s.stage == "slow" and (up or starting) then
		return as_step(say("slow", "Waking its Cloud machine is taking longer than usual…"))
	elseif starting then
		local stage = stage_words(s.stage)
		if stage then
			return as_step(say("waking_stage", `Waking its Cloud machine — {stage}…`, { stage = stage }))
		end
		return as_step(if which == "start"
			then say("starting", "Starting a Cloud machine…")
			else say("waking", "Waking its Cloud machine…"))
	elseif s.unknown then
		return as_step(say("starting", "Starting a Cloud machine…"))
	elseif state == "sleeping" or state == "stopping" then
		return as_step(say("waking", "Waking its Cloud machine…"))
	end
	return nil
end

function M.keep_step(shown: State?, now: State?, t: Turn): State?
	if now ~= nil or shown == nil or not t.sending or t.wake_failed or t.held then
		return now
	end
	local state = t.cloud and t.cloud.state
	if state == "ready" or state == "starting" or state == "provisioning" then
		return shown
	end
	return now
end

local function interrupted(why: string?): State
	if why then
		return { text = why }
	end
	return { text = say("interrupted", "Interrupted") }
end

function M.of(t: Turn): State?
	if not t.streaming then
		return nil
	end
	if not t.sending and t.done and t.started and t.started > 0 and t.started <= t.done then
		-- Its host finished this turn: the rows here are behind, not interrupted.
		return nil
	end
	local s = t.cloud
	if s then
		local state = s.state
		local starting = state == "starting" or state == "provisioning"
		local updating = s.stage == "updating" and (state == "ready" or starting)
		local slow = s.stage == "slow" and (state == "ready" or starting)
		if t.sending then
			return if t.wake_failed or t.held then nil else step(s)
		end
		if t.setup and (starting or updating or slow) then
			return nil
		end
		if state == "data_expired" then
			return interrupted(say("expired", "Interrupted — its Cloud machine's files are gone"))
		elseif s.wake_blocked and s.wake_blocked.reason == "disk_too_small" then
			return interrupted(say("blocked", "Interrupted — its Cloud machine can't wake"))
		elseif state == "error" then
			return interrupted(say("failed", "Interrupted — its Cloud machine failed"))
		elseif state == "sleeping" or state == "stopping" then
			return interrupted(say("asleep", "Interrupted — its Cloud machine went to sleep"))
		elseif updating then
			return { text = say("resuming_updating", "Resuming — updating its Cloud machine…"), spinner = true }
		elseif slow then
			return { text = say("resuming_slow", "Resuming — its Cloud machine is taking longer than usual to wake…"), spinner = true }
		elseif starting then
			return { text = say("resuming", "Resuming — waking its Cloud machine…"), spinner = true }
		elseif state == "deleting" or state == "off" then
			return interrupted()
		end
	elseif t.host_unreachable then
		if t.sending then
			return nil
		end
		local host = t.host or say("the_host", "its computer")
		return interrupted(say("unreachable", `Interrupted — can't reach {host}`, { host = host }))
	end
	if t.sending or t.live then
		return nil
	end
	if t.started and t.now - t.started < M.GRACE then
		return nil
	end
	return interrupted()
end

return M
