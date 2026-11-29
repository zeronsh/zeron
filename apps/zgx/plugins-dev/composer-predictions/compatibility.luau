local policy = require("./policy")

type Message = { role: string?, text: string? }
type Baseline = { [string]: boolean }

local MAX_MESSAGES = 400
local SETTLE_MS = 250
local EXPIRE_MS = 60000

local function baseline(messages: { [string]: Message }): Baseline?
	local seen = {}
	local count = 0
	for id, message in messages do
		count += 1
		if count > MAX_MESSAGES then
			return nil
		end
		if message.role == "assistant" and message.text and message.text ~= "" then
			seen[id] = true
		end
	end
	return seen
end

local function completion(messages: { [string]: Message }, seen: Baseline): string?
	local reply = nil
	local count = 0
	for id, message in messages do
		count += 1
		if count > MAX_MESSAGES then
			return nil
		end
		if not seen[id] and message.role == "assistant" and message.text and message.text ~= "" then
			if reply then
				return nil
			end
			reply = message.text
		end
	end
	return reply
end

local compatibility = {}

function compatibility.install(zeron: any, enabled: any, max_chars: any)
	local model = zeron.setting("model")
	local provider = zeron.setting("provider")
	local function automatic(): boolean
		return policy.auto(provider:get()) and policy.auto(model:get())
	end

	ui.effect(function()
		local auto = automatic()
		zeron.set_status("provider", {
			badge = if auto then "Compatibility" else "Needs host patch",
			tone = if auto then "neutral" else "warning",
			text = if auto then "Follow-ups use local rules on this host. No model is called."
				else "A manual provider or model needs the host patch. Choose Auto for local follow-ups.",
		})
	end)

	local message_records = ui.shared("plugin.composer-predictions.records", {} :: any)
	local active_route = ui.shared("zeron.route", { name = "home" } :: any)
	zeron.place {
		at = "#chat-composer >> #composer-toolbar",
		before = function()
			local context = zeron.context("session")
			if not context then
				return ui.div {}
			end
			local session = context.id
			local text = ui.use_state(nil :: string?)
			local generation = 0
			local previous = "off"
			local before = nil :: Baseline?
			local function phase(): string
				local route = active_route:get()
				local window = zeron.window()
				if not route or route.name ~= "session" or route.session ~= session or not window.shown
					or not window.active or enabled:get() ~= true or not automatic()
				then
					return "off"
				end
				local record = zeron.context_of("session", session)
				if not record.device then
					return "off"
				end
				if record.status == "working" then
					return "working"
				end
				return if record.status == nil or record.status == "done" then "settled" else "off"
			end
			local state = ui.computed(phase)
			local function messages(): { [string]: Message }
				return (message_records:peek() or {}).messages or {}
			end
			local function invalidate()
				generation += 1
				text:set(nil)
			end

			ui.effect(function()
				local current = state:get()
				if current == previous then
					return
				end
				local was = previous
				previous = current
				invalidate()
				if current == "working" and was == "settled" then
					before = baseline(messages())
					return
				end
				local seen = before
				before = nil
				if not seen or current ~= "settled" or was ~= "working" then
					return
				end
				local request = generation
				ui.after(SETTLE_MS, function()
					if request ~= generation or phase() ~= "settled" then
						return
					end
					local reply = completion(messages(), seen)
					local suggestion = if reply then policy.follow_up(reply) else nil
					local limit = policy.length(enabled:peek(), max_chars:peek())
					if not suggestion or not limit or #suggestion > limit then
						return
					end
					text:set(suggestion)
					ui.after(EXPIRE_MS, function()
						if request == generation then
							invalidate()
						end
					end)
				end)
			end)
			ui.on_cleanup(function()
				generation += 1
			end)

			local function visible(): boolean
				return text:get() ~= nil and state:get() == "settled"
			end
			return ui.show(visible, ui.row {
				class = "composer-predictions-compatibility",
				w_full = true,
				items = "center",
				gap = "$space.2",
				p = "$space.2",
				ui.text { function() return text:get() or "" end, color = "$text.secondary", grow = 1 },
				ui.button {
					label = "Copy follow-up",
					ui.text { "Copy follow-up" },
					on_click = function()
						local suggestion = text:peek()
						if suggestion and phase() == "settled" then
							ui.clipboard.write(suggestion)
							invalidate()
						end
					end,
				},
				ui.button { label = "Dismiss", on_click = invalidate, ui.text { "Dismiss" } },
			})
		end,
	}
end

return compatibility
