local host = ...

local tasks: { [thread]: () -> () } = {}

local function report(what: string, why: any)
	host.log(`{what}: {tostring(why)}`)
end

local function task(fn: (...any) -> any, finish: ((boolean, any) -> ())?, ...: any)
	local co = coroutine.create(fn)
	local function step(...: any)
		local ok, value = coroutine.resume(co, ...)
		if coroutine.status(co) == "dead" then
			tasks[co] = nil
			if finish then
				finish(ok, value)
			elseif not ok then
				report("a task failed", value)
			end
		end
	end
	tasks[co] = step
	step(...)
end

local Promise = {}
Promise.__index = Promise

local function promise(): any
	return setmetatable({ state = "pending", waiters = {} }, Promise)
end

local function settle(p: any, ok: boolean, value: any)
	if p.state ~= "pending" then
		return
	end
	p.state = if ok then "done" else "failed"
	if ok then
		p.value = value
	else
		p.error = value
	end
	local waiters = p.waiters
	p.waiters = {}
	for _, wake in waiters do
		wake()
	end
end

function Promise.after(self: any, fn: ((any) -> ())?, failed: ((any) -> ())?): any
	local function fire()
		if self.state == "done" then
			if fn then
				task(fn, nil, self.value)
			end
		elseif failed then
			task(failed, nil, self.error)
		else
			report("a promise failed and nothing caught it", self.error)
		end
	end
	if self.state == "pending" then
		table.insert(self.waiters, fire)
	else
		fire()
	end
	return self
end

function Promise.await(self: any): any
	if self.state == "pending" then
		local co = coroutine.running()
		local step = co and tasks[co]
		if not step then
			error("await works in a task: a handler, a tool, a timer, or zeron.task(fn)", 2)
		end
		table.insert(self.waiters, step)
		coroutine.yield()
	end
	if self.state == "failed" then
		error(self.error, 0)
	end
	return self.value
end

local ops: { [number]: any } = {}

local function op(kind: string, args: any): any
	local p = promise()
	ops[host.op(kind, args)] = p
	return p
end

local served: { [string]: { fn: (any, any) -> any, safe: boolean } } = {}
local tools: { [string]: (any, any) -> any } = {}
local timers: { { seconds: number, fn: (any) -> () } } = {}
local stops: { () -> () } = {}
local watches: { [number]: { folders: { string }, fn: (any) -> () } } = {}
local listeners: { { event: string, opts: any, fn: (any, any) -> () } } = {}

local function dispatch(kind: string, name: string, args: any, call: any, reply: number)
	local fn
	if kind == "method" then
		fn = served[name] and served[name].fn
	elseif kind == "tool" then
		fn = tools[name]
	elseif kind == "timer" then
		local timer = timers[tonumber(string.sub(name, 2)) or 0]
		fn = timer and timer.fn
	elseif kind == "event" then
		local listener = listeners[tonumber(string.sub(name, 2)) or 0]
		fn = listener and listener.fn
	end
	if not fn then
		host.unknown(reply)
		return
	end
	task(fn, function(ok: boolean, value: any)
		host.reply(reply, ok, value)
	end, args, call)
end

local function describe(): any
	local methods = {}
	for name, entry in served do
		methods[name] = entry.safe
	end
	local tool_names = {}
	for name in tools do
		table.insert(tool_names, name)
	end
	local timer_list = {}
	for i, timer in timers do
		table.insert(timer_list, { key = `#{i}`, seconds = timer.seconds })
	end
	local listener_list = {}
	for i, listener in listeners do
		table.insert(listener_list, { key = `@{i}`, event = listener.event, opts = listener.opts })
	end
	return { methods = methods, tools = tool_names, timers = timer_list, listeners = listener_list }
end

local function done(id: number, ok: boolean, value: any)
	local p = ops[id]
	ops[id] = nil
	if p then
		settle(p, ok, value)
	end
end

local function heard(id: number, changed: { [number]: any })
	local w = watches[id]
	if not w then
		return
	end
	local by_folder = {}
	for place, paths in changed do
		local folder = w.folders[place]
		if folder then
			by_folder[folder] = paths
		end
	end
	task(w.fn, nil, by_folder)
end

local function stopping()
	for _, fn in stops do
		local ok, why = pcall(fn)
		if not ok then
			report("on_stop failed", why)
		end
	end
end

local made: { [string]: any } = {}

local function service(id: string): any
	if made[id] then
		return made[id]
	end
	if id ~= host.plugin then
		error(`this service is {host.plugin}'s: require("./zeron")("{host.plugin}")`, 2)
	end
	local M = {}
	M.device = host.device
	M.json = host.json
	M.null = host.null

	function M.serve(name: string, fn: (any, any) -> any, opts: { safe: boolean? }?)
		assert(type(name) == "string" and name ~= "", "zeron.serve: a method's name")
		assert(type(fn) == "function", "zeron.serve: a function to answer it")
		assert(string.sub(name, 1, 1) ~= "@", "zeron.serve: names starting with @ are Zeron's")
		served[name] = { fn = fn, safe = (opts and opts.safe) == true }
	end

	function M.tool(tool: { name: string, run: (any, any) -> any })
		assert(type(tool) == "table" and type(tool.name) == "string", "zeron.tool { name, run }")
		assert(type(tool.run) == "function", "zeron.tool { name, run }: run is a function")
		tools[tool.name] = tool.run
	end

	function M.every(seconds: number, fn: (any) -> ())
		assert(type(seconds) == "number" and type(fn) == "function", "zeron.every(seconds, fn)")
		table.insert(timers, { seconds = math.max(30, seconds), fn = fn })
	end

	function M.on_stop(fn: () -> ())
		table.insert(stops, fn)
	end

	function M.watch(folders: { string }, fn: (any) -> (), opts: { quiet: number? }?): () -> ()
		assert(type(folders) == "table" and #folders > 0, "zeron.watch(folders, fn)")
		assert(type(fn) == "function", "zeron.watch(folders, fn)")
		local id = host.watch(folders, opts and opts.quiet)
		watches[id] = { folders = table.clone(folders), fn = fn }
		return function()
			if watches[id] then
				watches[id] = nil
				host.unwatch(id)
			end
		end
	end

	function M.emit(event: string, data: any)
		host.emit(event, data)
	end

	function M.folders(): any
		return op("folders", {})
	end

	function M.write_file(path: string, data: string, opts: { base64: boolean? }?): any
		assert(type(path) == "string" and type(data) == "string", "zeron.write_file(path, data, opts)")
		return op("write_file", { path = path, data = data, base64 = opts ~= nil and opts.base64 == true })
	end

	function M.run(program: string, args: { string }?, opts: { cwd: string?, stdin: string?, timeout: number?, env: { [string]: string }? }?): any
		local o = opts or {}
		return op("run", { program = program, args = args or {}, cwd = o.cwd, stdin = o.stdin, timeout = o.timeout, env = o.env })
	end

	function M.fetch(url: string, opts: { method: string?, headers: { [string]: string }?, body: string?, timeout: number?, binary: boolean? }?): any
		local o = opts or {}
		return op("fetch", { url = url, method = o.method, headers = o.headers, body = o.body, timeout = o.timeout, binary = o.binary })
	end

	-- A script it was given (an agent's), run here at once ("eval"):
	-- `ok, ...` (what it returned), or `false, why` for a syntax error, an
	-- error, or running past `budget_ms` (1000 unless said). It sees only
	-- `env`'s fields as its globals (no `zeron`, `require`, `getfenv`, …;
	-- pass `math` and the like if it should have them), and what it sets
	-- stays its own. Errors name it by `name` ("agent:3: …"). It runs to
	-- its end: it can't await.
	function M.eval(source: string, opts: { name: string?, env: { [string]: any }?, budget_ms: number? }?): (boolean, ...any)
		if not host.eval then
			error('zeron.eval needs the "eval" permission', 2)
		end
		assert(type(source) == "string", "zeron.eval(source, opts): the script's text")
		local o = opts or {}
		assert(o.env == nil or type(o.env) == "table", "zeron.eval: env is a table")
		assert(o.budget_ms == nil or type(o.budget_ms) == "number", "zeron.eval: budget_ms is a number")
		return host.eval(source, tostring(o.name or "script"), o.env or {}, o.budget_ms or 1000)
	end

	function M.notify(n: { title: string, body: string?, session: string? }): any
		return op("notify", { title = n.title, body = n.body, session = n.session })
	end

	function M.on(event: string, fn: (any, string) -> any, opts: { [string]: any }?)
		assert(type(event) == "string" and event ~= "", "zeron.on(event, fn)")
		assert(type(fn) == "function", "zeron.on(event, fn)")
		table.insert(listeners, {
			event = event,
			opts = opts or {},
			fn = function(data: any, call: any)
				return fn(data, (call and call.event) or event)
			end,
		})
	end

	local function agents(name: string, args: { [string]: any }?): any
		local a = table.clone(args or {})
		a.op = name
		return op("agents", a)
	end

	function M.usage(opts: { provider: string? }?): any
		return agents("usage", opts)
	end

	function M.usage_refresh(): any
		return agents("usage_refresh", {})
	end

	function M.accounts(opts: { provider: string? }?): any
		return agents("accounts", opts)
	end

	function M.switch_account(s: { provider: string, account: string, when_idle: boolean? }): any
		return agents("switch_account", s)
	end

	function M.pin_account(s: { provider: string, chat: string, account: string? }): any
		return agents("pin_account", s)
	end

	function M.pins(opts: { provider: string? }?): any
		return agents("pins", opts)
	end

	function M.models(harness: string): any
		return agents("models", { harness = harness })
	end

	function M.chat_model(chat: string): any
		return agents("chat_model", { chat = chat })
	end

	function M.set_model(s: { chat: string, model: string?, effort: string?, options: { [string]: string }? }): any
		return agents("set_model", s)
	end

	function M.send_message(s: { chat: string, text: string, attachments: { string }?, mode: string? }): any
		return agents("send_message", s)
	end

	function M.new_chat(s: { prompt: string, device: string?, project: string?, harness: string?, model: string?, effort: string?, cwd: string? }): any
		return agents("new_chat", s)
	end

	function M.answer(s: { chat: string, answers: any, request: string? }): any
		return agents("answer", s)
	end

	function M.measure_text(text: string, opts: { [string]: any }?): (number, number)
		return host.measure_text(text, opts)
	end

	function M.load_font(source: string | { base64: string }): { string }
		return host.load_font(source)
	end

	-- Pictures off the service's thread: decode, grid, resize, apply, release, cancel.
	function M.image(args: { [string]: any }): any
		return op("image", args)
	end

	function M.sleep(seconds: number): any
		return op("sleep", { seconds = seconds })
	end

	function M.task(fn: () -> ())
		task(fn)
	end

	M.db = {
		exec = function(sql: string, params: { any }?): any
			return op("db", { op = "exec", sql = sql, params = params or {} })
		end,
		query = function(sql: string, params: { any }?): any
			return op("db", { op = "query", sql = sql, params = params or {} })
		end,
	}

	function M.store(key: string, default: any): any
		local box = {}
		function box.get(_self: any): any
			local v = host.store_get(key)
			return if v == nil then default else v
		end
		box.peek = box.get
		function box.set(_self: any, value: any)
			host.store_set(key, value)
		end
		return box
	end

	made[id] = M
	return M
end

return service, dispatch, describe, done, stopping, heard
