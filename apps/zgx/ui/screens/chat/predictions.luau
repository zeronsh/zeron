local store = require("@app/screens/chat/store")
local route = require("@app/screens/shell/route")
local shared = require("@app/screens/chat/shared")
local split = require("@app/screens/shell/split")
local shell = require("@app/screens/shell/view")

export type Selection = {
	model: string?,
	harness: string,
	effort: string?,
	fast: boolean?,
	options: { [string]: string }?,
	access: string?,
	plan: boolean,
	request: { [string]: any },
}
type Capture = {
	view: string,
	session: string,
	completion: string,
	generation: number,
	selection: Selection,
}
type Ghost = { view: string, text: string, hint: boolean }

local available = ui.shared("chat.predictions.available", false)
local ghost = ui.shared("chat.predictions.ghost", nil :: Ghost?)
local composing = ui.shared("chat.predictions.composing", false)

local function same_selection(a: Selection, b: Selection): boolean
	if a.model ~= b.model or a.harness ~= b.harness or a.effort ~= b.effort or a.fast ~= b.fast
		or a.access ~= b.access or a.plan ~= b.plan
	then
		return false
	end
	for key, value in a.options or {} do
		if not b.options or b.options[key] ~= value then
			return false
		end
	end
	for key in b.options or {} do
		if not a.options or a.options[key] == nil then
			return false
		end
	end
	return true
end

local M = {}

function M.bind(
	read_session: () -> store.Session?,
	read_selection: (store.Session) -> Selection?,
	blocked: () -> boolean
)
	local focused = ui.state("chat_prediction_focus", false)
	local active = ui.state("chat_prediction_capture", nil :: Capture?)
	focused:set(false)
	active:set(nil)
	local watching, generation, previous = nil :: string?, nil :: number?, nil :: string?

	local function cancel()
		local capture = active:peek()
		if capture then
			active:set(nil)
			ui.invoke("chat.predictions.invalidate", { view = capture.view })
		end
	end

	local function visible(): store.Session?
		if not available:get() or not ui.window.active:get() or not ui.window.shown:get()
			or split.shown:get() ~= nil or shell.expanded:get() or shell.palette:get() or shell.add_project:get()
		then
			return nil
		end
		local s = read_session()
		if s and s.prediction_generation and route.current:get().name == "session" then
			return s
		end
		return nil
	end

	local function ready(s: store.Session): Selection?
		if not s.prediction_completion or s.running or s.ask or not focused:get() or composing:get()
			or shared.showing(true) ~= s.id or shared.text:get() ~= "" or #shared.cargo:get() > 0
			or next(shared.dropping:get()) ~= nil or #(s.queue or {}) > 0 or blocked()
		then
			return nil
		end
		return read_selection(s)
	end

	local function still_current(capture: Capture, s: store.Session, selection: Selection?): boolean
		return capture.session == s.id and capture.completion == s.prediction_completion
			and capture.generation == s.prediction_generation
			and selection ~= nil and same_selection(capture.selection, selection)
	end

	ui.effect(function()
		local s = visible()
		local capture = active:peek()
		if not s then
			watching, generation, previous = nil, nil, nil
			cancel()
			return
		end
		local selection = ready(s)
		if capture and not still_current(capture, s, selection) then
			cancel()
		end
		if watching ~= s.id or generation ~= s.prediction_generation then
			watching, generation, previous = s.id, s.prediction_generation, s.prediction_turn
			return
		end
		local completion = s.prediction_completion
		if not completion or completion == previous then
			return
		end
		previous = completion
		if not selection then
			return
		end
		local view = store.new_id()
		local request = table.clone(selection.request)
		request.session = s.id
		request.completion = completion
		request.view = view
		active:set {
			view = view,
			session = s.id,
			completion = completion,
			generation = s.prediction_generation :: number,
			selection = selection,
		}
		ui.invoke("chat.predictions.eligible", request)
	end)
	ui.on_cleanup(function()
		cancel()
		composing:set(false)
	end)

	local function get(): Ghost?
		local capture = active:get()
		if not capture then
			return nil
		end
		local result = ghost:get()
		if not result or result.view ~= capture.view then
			return nil
		end
		local s = visible()
		return if s and still_current(capture, s, ready(s)) then result else nil
	end

	local function focus(on: boolean)
		if not on then
			cancel()
			composing:set(false)
		end
		focused:set(on)
	end

	return { get = get, cancel = cancel, focus = focus }
end

return M
