--!strict
-- A bot's Memory: what it keeps to remember (its notes, which it writes as
-- it works, in Markdown), read as prose, and changed by hand. Edit (its
-- profile's bar, screens/orchestrator/panel_tabs) opens the Markdown in a
-- field, marked up as the Scratchpad's is; Save at its foot sends it
-- (`updateOrchestrator { notes }`), Cancel or Escape leaves it as it was.
--
--   Memory { of = fn -> bot id }
--   memory.editing                 the bot whose memory is being edited
--   memory.edit(id) / memory.save(id) / memory.cancel()
--   memory.notes(id)               what it keeps (tracked)

local ds = require("@ds")
local Markdown = require("@ds/markdown")
local md_edit = require("@ds/markdown_edit")
local rows = require("@account/rows")
local actions = require("@app/screens/orchestrator/actions")

local M = {}

-- (Kept across a reload, as what's open in the profile is.)
M.editing = ui.state("bot_memory_editing", nil :: string?)
local draft = ui.state("bot_memory_draft", "")

function M.notes(id: string?): string
	local o = rows.orchestrator(id)
	return if o and type(o.notes) == "string" then o.notes else ""
end

function M.edit(id: string)
	ui.batch(function()
		draft:set(M.notes(id))
		M.editing:set(id)
	end)
end

function M.cancel()
	M.editing:set(nil)
end

function M.save(id: string)
	local text = draft:peek()
	M.editing:set(nil)
	if text ~= M.notes(id) then
		actions.update(id, { notes = text })
	end
end

function M.Memory(props: { of: () -> string? }): Node
	local function editing(): boolean
		local id = props.of()
		return id ~= nil and M.editing:get() == id
	end
	local function notes(): string
		return M.notes(props.of())
	end
	local reading = ui.column {
		id = "bot-memory-read",
		w_full = true,
		ui.presence(function(): string
			return if notes() == "" then "empty" else "notes"
		end, function(kind: string): Node
			if kind == "empty" then
				return ds.EmptyState {
					icon = "lightbulb-minimalistic",
					size = "sm",
					title = ui.t("bots.memory.empty_title") :: any,
					body = ui.t("bots.memory.empty_body") :: any,
					action = {
						label = ui.t("bots.memory.write") :: any,
						on_click = function()
							local id = props.of()
							if id then
								M.edit(id)
							end
						end,
					},
				}
			end
			return Markdown { text = notes, breaks = true }
		end, { w_full = true }),
	}
	local writing = ui.column {
		id = "bot-memory-write",
		w_full = true,
		on_key = function(e: any): boolean?
			if e.key == "Escape" then
				M.cancel()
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
	}
	return ui.column {
		id = "bot-memory",
		w_full = true,
		ui.show(function(): boolean
			return not editing()
		end, reading),
		ui.show(editing, writing),
	}
end

return M
