--!strict
-- A bot's Memory tab: what it keeps to remember (its notes, which it writes
-- as it works, in Markdown), read as prose, and changed by hand. Edit opens
-- the Markdown in a field, marked up as the Scratchpad's is; Save sends it
-- (`updateOrchestrator { notes }`), Cancel or Escape leaves it as it was.
--
--   Memory { of = fn -> bot id }

local ds = require("@ds")
local Markdown = require("@ds/markdown")
local md_edit = require("@ds/markdown_edit")
local rows = require("@account/rows")
local actions = require("@app/screens/orchestrator/actions")

local M = {}

function M.Memory(props: { of: () -> string? }): Node
	local editing = ui.use_state(false)
	local draft = ui.use_state("")
	local function notes(): string
		local o = rows.orchestrator(props.of())
		return if o and type(o.notes) == "string" then o.notes else ""
	end
	local function edit()
		ui.batch(function()
			draft:set(notes())
			editing:set(true)
		end)
	end
	local function save()
		local id = props.of()
		local text = draft:peek()
		editing:set(false)
		if id and text ~= notes() then
			actions.update(id, { notes = text })
		end
	end
	local reading = ui.column {
		id = "bot-memory-read",
		w_full = true,
		gap = "$space.3",
		ui.presence(function(): string
			return if notes() == "" then "empty" else "notes"
		end, function(kind: string): Node
			if kind == "empty" then
				return ds.EmptyState {
					icon = "lightbulb-minimalistic",
					size = "sm",
					title = ui.t("bots.memory.empty_title") :: any,
					body = ui.t("bots.memory.empty_body") :: any,
					action = { label = ui.t("bots.memory.write") :: any, on_click = edit },
				}
			end
			return ui.column {
				w_full = true,
				gap = "$space.3",
				Markdown { text = notes, breaks = true },
				ui.row {
					ds.Button { ui.t("bots.memory.edit") :: any, id = "bot-memory-edit", tone = "secondary", size = "sm", on_click = edit },
				},
			}
		end, { w_full = true }),
	}
	local writing = ui.column {
		id = "bot-memory-write",
		w_full = true,
		gap = "$space.3",
		on_key = function(e: any): boolean?
			if e.key == "Escape" then
				editing:set(false)
				return true
			end
			return nil
		end,
		ds.TextArea {
			value = draft,
			label = ui.t("bots.memory.label") :: any,
			hint = ui.t("bots.memory.hint") :: any,
			rows = 6,
			max_rows = 20,
			autofocus = true,
			highlight = md_edit.highlight,
			w_full = true,
		},
		ui.row {
			gap = "$space.2",
			justify = "end",
			w_full = true,
			ds.Button { ui.t("common.cancel") :: any, tone = "ghost", size = "sm", on_click = function()
				editing:set(false)
			end },
			ds.Button { ui.t("bots.memory.save") :: any, id = "bot-memory-save", tone = "primary", size = "sm", on_click = save },
		},
	}
	return ui.column {
		id = "bot-memory",
		w_full = true,
		ui.show(function(): boolean
			return not editing:get()
		end, reading),
		ui.show(function(): boolean
			return editing:get()
		end, writing),
	}
end

return M
