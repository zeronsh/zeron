--!strict
-- What a chat's agent proposes, in its conversation, under the reply that
-- proposed it: to orchestrate the chat with a crew, or to make a bot. A
-- card on the raised surface, its edge in the accent: "Proposal" over it,
-- the question, what it would be (its words, a line each), and its three
-- answers, the first the way on. Its words are the caller's (the screen
-- says the machines, the routines and what it may use in the person's
-- terms); answered, it goes, and the transcript's record of the answer
-- stands for it (ds/orch_injected).
--
--   Proposal {
--     kind = "orchestrate" | "bot",
--     title = "Orchestrate this chat with a crew of 3?",
--     about = "Watches your pull requests…",     -- under the title (a bot's purpose)
--     lines = function() return { "Threads: …", … } end,
--     answers = { "Start", "Adjust limits", "No, do them here" },
--     on_answer = function(n) end,               -- 1, 2 or 3
--     busy = function() return n? end,           -- the answer on its way
--   }

local Button = require("@self/button")
local Icon = require("@self/icon")
local Text = require("@self/text")
local Surface = require("@self/surface")
local locale = require("@self/locale")

export type Props = {
	id: string?,
	kind: "orchestrate" | "bot",
	title: string | () -> string,
	about: (string | () -> string?)?,
	lines: () -> { string },
	answers: { string },
	on_answer: (n: number) -> (),
	busy: (() -> number?)?,
}

local function line(text: string): Node
	return ui.row {
		class = "orch-proposal-line",
		w_full = true,
		gap = "$space.2",
		items = "start",
		Text { "\u{2022}", literal = true, style = "body", tone = "tertiary", shrink = 0, aria_hidden = true },
		Text {
			text,
			literal = true,
			style = "body",
			tone = "secondary",
			wrap = true,
			grow = 1,
			min_w = 0,
			selectable = true,
		},
	}
end

return ui.component(function(props: Props): Node
	local function busy(): number?
		return if props.busy then props.busy() else nil
	end
	local buttons: { Node } = {}
	for n, label in props.answers do
		table.insert(
			buttons,
			Button {
				ui.text { label, literal = true },
				class = `orch-proposal-answer orch-proposal-answer-{n}`,
				tone = if n == 1 then "primary" else "secondary",
				busy = function(): boolean
					return busy() == n
				end,
				disabled = function(): boolean
					local b = busy()
					return b ~= nil and b ~= n
				end,
				on_click = function()
					if busy() == nil then
						props.on_answer(n)
					end
				end,
			}
		)
	end
	local about = props.about
	return Surface {
		id = props.id,
		class = `orch-proposal orch-proposal-{props.kind}`,
		kind = "raised",
		role = "group",
		label = function(): string
			local t = props.title
			return locale.s("ds.orch.proposal.named", { title = if type(t) == "function" then t() else t })
		end,
		w_full = true,
		rounded = "$radius.xl",
		border_color = "$zeron.tone.accent.edge",
		p = "$space.4",
		gap = "$space.3",
		ui.row {
			gap = "$space.2",
			items = "center",
			color = "$zeron.tone.accent.ink",
			Icon { name = if props.kind == "bot" then "bot" else "users-group-rounded", size = 14, aria_hidden = true },
			ui.text { locale.t("ds.orch.proposal.label"), text_size = "$font.size.xs", line_height = "$font.line.xs", weight = "$font.weight.medium" },
		},
		ui.column {
			w_full = true,
			gap = "$zeron.space.hair",
			Text {
				props.title,
				literal = true,
				style = "heading",
				tone = "primary",
				wrap = "balance",
				w_full = true,
				selectable = true,
			},
			if about
				then ui.show(
					function(): boolean
						local a = if type(about) == "function" then about() else about
						return a ~= nil and a ~= ""
					end,
					Text {
						function(): string
							local a = if type(about) == "function" then about() else about
							return a or ""
						end,
						literal = true,
						style = "body",
						tone = "secondary",
						wrap = true,
						w_full = true,
						selectable = true,
					}
				)
				else nil,
		},
		ui.column {
			class = "orch-proposal-lines",
			w_full = true,
			gap = "$space.1",
			ui.each(ui.computed(props.lines), function(text: string): Node
				return line(text)
			end, {
				key = function(text: string): string
					return text
				end,
				w_full = true,
				gap = "$space.1",
			}),
		},
		ui.row {
			class = "orch-proposal-answers",
			w_full = true,
			flex_wrap = true,
			gap = "$space.2",
			table.unpack(buttons),
		},
	}
end)
