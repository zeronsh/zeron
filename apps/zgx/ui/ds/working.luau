local RollText = require("@self/roll_text")
local status = require("@self/status")
local locale = require("@self/locale")
local control = require("@self/control")
local Button = require("@self/button")
local offers = ui.shared("chat.quiet_turns", {} :: { [string]: string })

export type Props = { since: number | () -> number, seed: number?, sending: (() -> boolean)? }

local WORDS = {
	"ds.working.words.zeroning",
	"ds.working.words.thinking",
	"ds.working.words.pondering",
	"ds.working.words.scheming",
	"ds.working.words.brewing",
	"ds.working.words.weaving",
	"ds.working.words.tinkering",
	"ds.working.words.musing",
	"ds.working.words.composing",
	"ds.working.words.sifting",
	"ds.working.words.untangling",
	"ds.working.words.distilling",
	"ds.working.words.sketching",
	"ds.working.words.plotting",
	"ds.working.words.riffing",
	"ds.working.words.combobulating",
	"ds.working.words.percolating",
	"ds.working.words.marinating",
	"ds.working.words.noodling",
	"ds.working.words.puzzling",
	"ds.working.words.conjuring",
}
local ROTATE = 7

return ui.component(function(props: Props): Node
	local now = ui.use_state(ui.now() / 1000)
	local shown = true
	ui.every(1000, function()
		if shown then
			now:set(ui.now() / 1000)
		end
	end)
	local seed = props.seed or 0
	local function since(): number
		local given: any = props.since
		if type(given) == "function" then
			local call: () -> number = given
			return call()
		end
		return given
	end
	local function sending(): boolean
		return props.sending ~= nil and props.sending()
	end
	-- The engine supplies a single-use offer for one live turn. The
	-- rotating word and elapsed time cannot tell us whether it is idle.
	local session = ui.use_context("session", nil)
	local function offer(): string?
		local id = control.value(session)
		return if type(id) == "string" and not sending() then offers:get()[id] else nil
	end
	local function seconds(): number
		return math.max(0, math.floor(now:get() - since()))
	end
	return ui.row {
		h = 26,
		gap = "$space.2",
		items = "center",
		selectable = false,
		label = locale.t("ds.working.label"),
		on_visible = function(visible: boolean)
			local was = shown
			shown = visible
			if visible and not was then
				now:set(ui.now() / 1000)
			end
		end,
		status.StatusIcon { kind = "working", size = 16 },
		RollText {
			function(): string
				if sending() then
					return locale.s("ds.working.sending")
				end
				local word = WORDS[(seed + seconds() // ROTATE) % #WORDS + 1]
				return locale.s("ds.working.word", { word = locale.s(word) })
			end,
			rolls = function(): boolean
				return shown
			end,
			glide = false,
			text_size = "$font.size.md",
			color = "$text.secondary",
		},
		ui.text {
			function(): string
				return if sending() then "" else status.elapsed(seconds())
			end,
			tabular = true,
			text_size = "$font.size.md",
			color = "$text.tertiary",
		},
		ui.presence(offer, function(token: string): Node
			local id = control.value(session)
			local busy = ui.use_state(false)
			return Button {
				locale.t("ds.working.continue_turn"),
				size = "xs", tone = "secondary", busy = busy,
				tooltip = locale.t("ds.working.continue_hint"),
				on_click = function()
					if busy:peek() or control.value(session) ~= id or offer() ~= token then return end
					busy:set(true)
					ui.call("chat.continue_quiet", { id = id, token = token }):after(function()
						busy:set(false)
					end, function()
						busy:set(false)
					end)
				end,
			}
		end),
	}
end)
