--!strict
-- A bot's Workflows tab: its flows, one row each (its name; what starts it:
-- the triggers that start it, else by hand; its last run), a click or Enter
-- opening it in its profile (the shipped editor). New workflow is its
-- profile's bar's (screens/orchestrator/panel_tabs). A row's ⋯ (pointer
-- only, as Capabilities' rows: the flow's own view holds the same) deletes
-- it, asked once.
--
--   Workflows { of = fn -> bot id, on_open = fn(flow id) }
--   workflows.create(bot, on_open)   a new one, opened
--   workflows.can_add(bot)           New workflow offered beside the list
--   workflows.starts(bot, flow id)   what starts it, in words
--   workflows.last_run(flow id)      its last run, in words ("" with none)

local ds = require("@ds")
local locale = require("@ds/locale")
local status = require("@ds/status")
local orchestration = require("@account/orchestration")
local flows = require("@app/screens/orchestrator/flows")
local words = require("@app/screens/orchestrator/bot_words")
local Flow = require("@ds/orch_flow")
local MenuButton = require("@ds/orch_card").MenuButton
local ListRow = require("@ds/list_row").ListRow
local toast = require("@ds/toast")

local M = {}

local function s(key: string, args: { [string]: any }?): string
	return locale.s(key, args)
end

function M.starts(bot: string?, flow_id: string): string
	local out: { string } = {}
	for _, t in orchestration.triggers_of(bot) do
		local th = t["then"] or {}
		if th.kind == "start_flow" and th.flow_id == flow_id and t.enabled ~= false then
			table.insert(out, words.source(t))
		end
	end
	return if #out == 0 then s("bots.flows.by_hand") else table.concat(out, ", ")
end

local RUN_WORDS: { [string]: string } = {
	running = "bots.flows.run.running",
	blocked = "bots.flows.run.waiting",
	finished = "bots.flows.run.finished",
	stopped = "bots.flows.run.stopped",
}

function M.last_run(flow_id: string): string
	local r = orchestration.runs_of(flow_id)[1]
	if not r then
		return s("bots.flows.run.never")
	end
	local key = RUN_WORDS[r.state or ""] or "bots.flows.run.finished"
	local at = r.ended or r.started
	return s(key, { ago = if type(at) == "number" then locale.ago(status.since(at)) else "" })
end

-- A first flow: what starts it, the bot doing the step, the finish.
function M.starter(): any
	local f = Flow.blank()
	f.name = s("bots.flows.new_name")
	local step = Flow.add(f, "bot", 0, 160)
	if step then
		f.edges = { { from = "1", to = step.id, condition = "always" }, { from = step.id, to = "2", condition = "always" } }
		for _, n in f.nodes do
			if n.kind == "finish" then
				n.y = 320
			end
		end
	end
	return f
end

-- A new workflow for bot `bot`, opened.
function M.create(bot: string, on_open: (flow_id: string) -> ())
	local made = flows.create(bot, M.starter())
	on_open(made.id)
	made:after(function() end, function()
		toast.show { title = s("bots.flows.create_failed"), tone = "danger" }
	end)
end

-- Whether New workflow is offered beside its list (the empty one offers
-- it itself; an engine from before workflow rows has its one).
function M.can_add(bot: string?): boolean
	return #flows.list(bot) > 0 and flows.rows()
end

function M.Workflows(props: { of: () -> string?, on_open: (flow_id: string) -> () }): Node
	local list = ui.computed(function(): { any }
		return flows.list(props.of())
	end)
	local function row(e: any, _i: number, now: State<any>): Node
		local menu_open = ui.use_state(false)
		local function cur(): any
			return now:get()
		end
		return ListRow {
			id = `bot-flow-{e.id}`,
			label = function(): string
				return cur().name
			end,
			on_click = function()
				props.on_open(now:peek().id)
			end,
			ui.row {
				w_full = true,
				px = "$space.4",
				py = "$space.3",
				gap = "$space.3",
				items = "center",
				ui.column {
					grow = 1,
					min_w = 0,
					gap = "$zeron.space.hair",
					ds.FadeText {
						function(): string
							return cur().name
						end,
						text_size = "$font.size.md",
						line_height = "$font.line.md",
						weight = "$font.weight.medium",
						color = "$text.primary",
						min_w = 0,
					},
					ds.FadeText {
						function(): string
							local c = cur()
							return `{M.starts(props.of(), c.id)} · {M.last_run(c.id)}`
						end,
						text_size = "$font.size.sm",
						line_height = "$font.line.sm",
						color = "$text.tertiary",
						min_w = 0,
					},
				},
				ui.show(function(): boolean
					return cur().legacy ~= true
				end, MenuButton {
					label = function(): string
						return s("bots.flows.menu", { name = cur().name })
					end,
					open = menu_open,
					shown = function(): boolean
						return true
					end,
					items = function(): { any }
						return {
							{
								label = s("bots.flows.delete"),
								icon = "trash-bin-minimalistic",
								danger = true,
								confirm = s("bots.flows.delete_confirm"),
								on_select = function()
									flows.remove_row(now:peek().id):after(function() end, function()
										toast.show { title = s("bots.flows.delete_failed"), tone = "danger" }
									end)
								end,
							},
						}
					end,
				}),
			},
		}
	end
	local function create()
		local bot = props.of()
		if bot then
			M.create(bot, props.on_open)
		end
	end
	return ui.column {
		id = "bot-workflows",
		w_full = true,
		gap = "$space.3",
		ds.Settings.Each(list, row, { key = function(e: any): string
			return e.id
		end }),
		ui.show(function(): boolean
			return #list:get() == 0
		end, ds.EmptyState {
			icon = "widget",
			size = "sm",
			title = ui.t("bots.flows.empty_title") :: any,
			body = ui.t("bots.flows.empty_body") :: any,
			action = { label = ui.t("bots.flows.new") :: any, icon = "plus", on_click = create },
		}),
	}
end

return M
