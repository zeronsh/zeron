--!strict
-- A held action, as its Approval shows it: what will be sent, where, and
-- where it stands. Its label ("Send an email to Lena Fischer"); its
-- connector and tool, the machine that runs it, and when it expires; then
-- each field it will send, a line each (long words wrap; a value that isn't
-- words shown as it is). Cut short by the engine (`truncated`), it says so
-- with Show all, and while it does it can't be approved or edited. Being
-- edited, each field is a field to change. Past held (running, done, failed,
-- expired, refused), what came of it.
--
--   Held {
--     action = function() return ask.action end,   -- { id, label, server,
--                     tool, args_preview, exec_on, expires, state, outcome?,
--                     truncated? }
--     connector_name = function(server) end, device_name = function(id) end,
--     editing = State<boolean>, edits = State<{ [field] = text }>,
--     full = function() return the whole arguments, once shown, or nil end,
--     on_full = function() end?,                 -- Show all (nil: not yet)
--   }
--   Held.fields(args)          its fields in order: { { key, value } }
--   Held.text_of(value)        a field's value as words
--   Held.value_of(text, was)   words back as a value of the field's kind
--   Held.complete(action, full)  whether it's all shown (not cut, or shown
--                              whole since)

local TextField = require("@self/text_field")
local TextArea = require("@self/text_area")
local Text = require("@self/text")
local FadeText = require("@self/fade_text")
local Callout = require("@self/banner").Callout
local locale = require("@self/locale")
local status = require("@self/status")

local M = {}

-- Fields people read first, in this order; the rest after, by name.
local FIRST = { "to", "cc", "bcc", "channel", "repo", "title", "subject", "name", "labels", "text", "message", "body", "content" }

function M.fields(args: any): { { key: string, value: any } }
	local out: { { key: string, value: any } } = {}
	if type(args) ~= "table" then
		if args ~= nil then
			table.insert(out, { key = "", value = args })
		end
		return out
	end
	local seen: { [string]: boolean } = {}
	for _, k in FIRST do
		if args[k] ~= nil then
			table.insert(out, { key = k, value = args[k] })
			seen[k] = true
		end
	end
	local rest: { string } = {}
	for k in args :: { [any]: any } do
		if type(k) == "string" and not seen[k] then
			table.insert(rest, k)
		end
	end
	table.sort(rest)
	for _, k in rest do
		table.insert(out, { key = k, value = args[k] })
	end
	return out
end

function M.text_of(v: any): string
	if type(v) == "string" then
		return v
	elseif v == nil then
		return ""
	end
	local ok, s = pcall(function(): any
		return ui.json.encode(v)
	end)
	return if ok and type(s) == "string" then s else tostring(v)
end

-- Words back as the field's kind: words stay words; what was a number, a
-- list or a table is read as JSON (as it was, where that fails).
function M.value_of(text: string, was: any): any
	if type(was) == "string" or was == nil then
		return text
	end
	local ok, v = pcall(function(): any
		return ui.json.decode(text)
	end)
	return if ok and v ~= nil then v else was
end

function M.complete(a: any, full: any): boolean
	return not (type(a) == "table" and a.truncated == true) or full ~= nil
end

local STATE_KEYS: { [string]: string } = {
	running = "ds.orch.action.running",
	done = "ds.orch.action.done",
	failed = "ds.orch.action.failed",
	expired = "ds.orch.action.expired",
	refused = "ds.orch.action.refused",
}

local LONG = 80

export type Props = {
	action: () -> any,
	connector_name: ((server: string) -> string?)?,
	device_name: ((id: string) -> string?)?,
	editing: State<boolean>,
	edits: State<{ [string]: string }>,
	full: (() -> any)?,
	on_full: (() -> ())?,
}

function M.Held(props: Props): Node
	local function a(): any
		return props.action() or {}
	end
	local function args(): any
		local whole = if props.full then props.full() else nil
		return if whole ~= nil then whole else a().args_preview
	end
	local list = ui.computed(function(): { any }
		return M.fields(args())
	end)
	local function where(): string
		local x = a()
		local parts: { string } = {}
		local name = (props.connector_name and props.connector_name(x.server or "")) or x.server or ""
		table.insert(parts, if (x.tool or "") ~= "" then `{name} · {x.tool}` else name)
		if type(x.exec_on) == "string" and x.exec_on ~= "" then
			local on = (props.device_name and props.device_name(x.exec_on)) or x.exec_on
			table.insert(parts, locale.s("ds.orch.action.on", { machine = on }))
		end
		if x.state == "held" and type(x.expires) == "number" then
			local left = x.expires - os.time()
			table.insert(parts, if left > 0 then locale.s("ds.orch.action.expires", { t = locale.ago_short(left) }) else locale.s("ds.orch.action.expired_short"))
		end
		return table.concat(parts, " · ")
	end
	local function field(f: { key: string, value: any }): Node
		local key = f.key
		local function value(): string
			return M.text_of(f.value)
		end
		local long = #value() > LONG or string.find(value(), "\n", 1, true) ~= nil
		local draft = ui.use_state(value())
		ui.effect(function()
			local text = draft:get()
			if props.editing:peek() then
				props.edits:set_key({ key }, text)
			end
		end)
		-- (Editing starts from what's shown.)
		ui.effect(function()
			if props.editing:get() then
				draft:set(value())
			end
		end)
		local label = if key ~= "" then key else locale.s("ds.orch.action.value")
		return ui.column {
			class = "orch-action-field",
			w_full = true,
			gap = "$zeron.space.hair",
			ui.show(function(): boolean
				return not props.editing:get()
			end, ui.column {
				w_full = true,
				gap = "$zeron.space.hair",
				Text { label, literal = true, style = "label", tone = "tertiary" },
				Text { value, literal = true, style = "body", tone = "primary", wrap = true, selectable = true, w_full = true },
			}),
			ui.show(function(): boolean
				return props.editing:get()
			end, if long
				then TextArea { value = draft, label = label, rows = 4, max_rows = 14, w_full = true }
				else TextField { value = draft, label = label, w_full = true }),
		}
	end
	return ui.column {
		id = "orch-action",
		class = "orch-action",
		w_full = true,
		gap = "$space.3",
		ui.column {
			w_full = true,
			gap = "$zeron.space.hair",
			Text {
				function(): string
					return a().label or ""
				end,
				literal = true,
				style = "heading",
				tone = "primary",
				wrap = true,
			},
			FadeText { where, literal = true, text_size = "$font.size.sm", line_height = "$font.line.sm", color = "$text.tertiary", min_w = 0 },
		},
		-- Cut short: Show all, before it can be approved.
		ui.show(function(): boolean
			return not M.complete(a(), if props.full then props.full() else nil)
		end, ui.div {
			id = "orch-action-cut",
			w_full = true,
			Callout {
				tone = "warning",
				title = locale.t("ds.orch.action.cut"),
				body = if props.on_full then locale.t("ds.orch.action.cut_body") else locale.t("ds.orch.action.cut_later"),
				action = if props.on_full then { label = locale.t("ds.orch.action.show_all"), on_click = props.on_full } else nil,
			},
		}),
		ui.column {
			id = "orch-action-fields",
			w_full = true,
			gap = "$space.3",
			ui.each(list, function(f: any): Node
				return field(f)
			end, { key = function(f: any): string
				return f.key
			end, w_full = true, gap = "$space.3" }),
		},
		-- Past held: what came of it.
		ui.show(function(): boolean
			return STATE_KEYS[a().state or ""] ~= nil
		end, ui.row {
			id = "orch-action-state",
			w_full = true,
			gap = "$space.2",
			items = "start",
			ui.div {
				shrink = 0,
				status.StatusIcon {
					kind = function(): status.Kind
						local s = a().state
						return if s == "done" then "done" elseif s == "running" then "working" else "failed"
					end,
				},
			},
			Text {
				function(): string
					local x = a()
					local key = STATE_KEYS[x.state or ""]
					local said = if key then locale.s(key) else ""
					local outcome = x.outcome
					return if type(outcome) == "string" and outcome ~= "" then `{said} {outcome}` else said
				end,
				literal = true,
				style = "caption",
				tone = "secondary",
				wrap = true,
				grow = 1,
				min_w = 0,
			},
		}),
	}
end

return M
