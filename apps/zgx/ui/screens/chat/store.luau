-- A chat as the host keeps it (src/chat.rs): the session open in this window, its transcript and what streams into it, the models to choose from, and what can be

local Transcript = require("@ds/transcript")
local ToolDetail = require("@ds/tool_detail")
local ds = require("@ds")
local shared = require("@app/screens/chat/shared")
local prefs = require("@app/screens/settings/prefs")
local route = require("@app/screens/shell/route")

local M = {}

-- What the transcript asks the host for: a long reply's blocks (src/chat.rs
-- `set_aside`), a tool's stored blob and a command's whole output.
local function blocks(name: string, arg: any): { any }
	local ok, list = pcall(ui.call_sync, name, arg)
	return if ok and type(list) == "table" then list else {}
end
Transcript.set_source {
	run = function(id: string, key: string): { any }
		return blocks("chat.reply_run", { id = id, key = key })
	end,
	blocks = function(id: string): { any }
		return blocks("chat.reply_blocks", id)
	end,
	run_of = function(id: string, block: string): string?
		local ok, at = pcall(ui.call_sync, "chat.reply_run_of", { id = id, block = block })
		return if ok and type(at) == "string" then at else nil
	end,
}
ToolDetail.fetch = function(blob_ref: string): any
	return ui.call("chat.tool_blob", { ref = blob_ref })
end
ToolDetail.fetch_output = function(chat: string, id: string, execution_key: string?): any
	return ui.call("chat.tool_output", { chat = chat, id = id, execution_key = execution_key })
end

export type Message = Transcript.Message
export type Draft = Transcript.Draft
export type Ask = {
	request: string,
	kind: "approval" | "question",
	approval: any?,
	question: any?,
}
export type Session = {
	id: string,
	state: string,
	title: string?,
	project: string?,
	device: string?,
	cwd: string?,
	harness: string?,
	agent: string?,
	model: string?,
	model_label: string?,
	effort: string?,
	fast: boolean?,
	options: { [string]: string }?,
	access: string?,
	plan: boolean?,
	running: boolean?,
	context: number?,
	context_tokens: number?,
	context_window: number?,
	ask: Ask?,
	queue: { any }?,
	todos: { any }?,
	tasks: { any }?,
	notice: any?,
}
export type Catalog = { state: string, harnesses: { ds.Harness }, models: { ds.Model } }
-- Each agent of it says how its models stand (`status`): "loading",
-- "ready", "empty" (none: signed out, most likely) or "error" (the look
-- failed, `error` its words). An agent without models is still listed.
export type Request = {
	session: string?,
	text: string,
	attachments: { { kind: string, path: string, name: string } }?,
	appshots: { any }?,
	project: string?,
	device: string?,
	checkout: string?,
	branch: string?,
	harness: string?,
	model: string?,
	effort: string?,
	fast: boolean?,
	options: { [string]: string }?,
	access: string?,
	plan: boolean?,
	fresh: boolean?,
	cwd: string?,
	worktree: boolean?,
	message_id: string?,
}

M.session = ui.shared("chat.session", nil :: Session?)
M.messages = ui.shared("chat.messages", {} :: { Message })
M.draft = ui.shared("chat.draft", { id = "", text = "" } :: Draft)
M.catalog = ui.shared("chat.catalog", { state = "looking", harnesses = {}, models = {} } :: Catalog)

function M.offers_auto(model: string?): boolean
	if not model then
		return true
	end
	local harness = string.match(model, "^([^/]+)/")
	for _, h in (M.catalog:get() :: any).harnesses do
		if h.id == harness then
			return h.auto == true
		end
	end
	return true
end
local function quietly(p: any)
	p:after(function() end, function() end)
end

local watching = ui.shared("chat.watching", "")
function M.open(id: string?)
	local key = id or ""
	if watching:peek() == key then
		return
	end
	watching:set(key)
	ui.invoke("chat.open", id)
end
route.opening = function(id: string)
	M.open(id)
end

function M.creating(req: Request)
	ui.invoke("chat.creating", req)
end
function M.created(id: string)
	ui.invoke("chat.created", id)
end
function M.create_failed(id: string)
	ui.invoke("chat.create_failed", id)
end

function M.new_id(): string
	local hex = "0123456789abcdef"
	local out = {}
	for i = 1, 32 do
		local n = math.random(1, 16)
		if i == 13 then
			n = 5
		elseif i == 17 then
			n = 9 + (n % 4)
		end
		table.insert(out, string.sub(hex, n, n))
	end
	local s = table.concat(out)
	return `{string.sub(s, 1, 8)}-{string.sub(s, 9, 12)}-{string.sub(s, 13, 16)}-{string.sub(s, 17, 20)}-{string.sub(s, 21, 32)}`
end

function M.send(req: Request): any
	return ui.call("chat.send", req)
end

function M.warm(id: string, req: Request, typed: boolean): any
	local p = ui.call("chat.warm", { id = id, req = req, typed = typed })
	quietly(p)
	return p
end
function M.unwarm(id: string)
	quietly(ui.call("chat.unwarm", { id = id }))
end
function M.warm_cleared(id: string)
	quietly(ui.call("chat.warm_cleared", { id = id }))
end
function M.warm_taken(id: string)
	ui.invoke("chat.warm_taken", id)
end

export type Ref = { name: string, current: boolean, worktree: string? }

function M.refs(path: string, device: string?): any
	return ui.call("chat.refs", { path = path, device = device })
end

function M.paste_image(): any
	return ui.call("chat.paste_image", nil)
end

function M.remove_held(id: string, item: string, message: string?): any
	return ui.call("chat.remove_held", { id = id, item = item, message = message })
end

function M.retry(id: string, message: string)
	quietly(ui.call("chat.retry", { id = id, message = message }))
end

function M.interrupt(id: string)
	quietly(ui.call("chat.interrupt", id))
end

function M.approve(id: string, request: string, scope: string)
	quietly(ui.call("chat.respond", { id = id, request = request, decision = scope }))
end

function M.deny(id: string, request: string)
	quietly(ui.call("chat.respond", { id = id, request = request, decision = "deny" }))
end

function M.question_back(id: string, request: string): any
	return ui.call("chat.question_back", { id = id, request = request })
end

function M.answer(id: string, request: string, answer: { values: { string }, text: string })
	quietly(ui.call("chat.respond", {
		id = id,
		request = request,
		decision = "answer",
		values = answer.values,
		text = answer.text,
	}))
end

function M.configure(id: string, patch: { [string]: any })
	local args = table.clone(patch)
	args.id = id
	quietly(ui.call("chat.configure", args))
end

function M.queue_edit(id: string, item: string): any
	return ui.call("chat.queue_edit", { id = id, item = item })
end

function M.queue_finish(id: string, item: string, action: string, text: string?, attachments: { any }?): any
	return ui.call("chat.queue_finish", { id = id, item = item, action = action, text = text, attachments = attachments })
end

function M.queue(id: string, op: { [string]: any }, failed: (() -> ())?)
	local args = table.clone(op)
	args.id = id
	local call = ui.call("chat.queue", args)
	if failed then
		call:after(function() end, failed)
	else
		quietly(call)
	end
end

function M.insert(text: string, inline: boolean?)
	local now = shared.text:peek()
	local sep = if now == "" or inline or string.sub(now, -1) == "\n" then "" else "\n"
	shared.text:set(now .. sep .. text)
	shared.focus:add(1)
end

function M.load_catalog()
	ui.invoke("chat.catalog")
end

function M.refresh_catalog()
	ui.invoke("chat.catalog_fresh")
end

function M.retry_catalog(harness: string)
	ui.invoke("chat.catalog_retry", { harness = harness })
end

function M.respond_child(chat: string, request: string, decision: string, option: string?): any
	return ui.call("chat.respond_child", { chat = chat, request = request, decision = decision, option = option })
end

function M.stop_task(session: string, task: string): any
	return ui.call("chat.stop_task", { session = session, task = task })
end

function M.catalog_on(device: string?)
	ui.invoke("chat.catalog_on", { device = device })
end

function M.escape_chat(id: string, running: boolean): boolean
	if shared.let_go() then
		return true
	end
	if not prefs.escape_stops:peek() or not running then
		return false
	end
	M.interrupt(id)
	return true
end

function M.escape(): boolean
	if shared.let_go() then
		return true
	end
	if not prefs.escape_stops:peek() then
		return false
	end
	local now = route.current:peek()
	local s = M.session:peek()
	if now.name ~= "session" or not s or s.id ~= now.session or not s.running then
		return false
	end
	M.interrupt(s.id)
	return true
end

return M
