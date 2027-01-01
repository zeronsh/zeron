--!strict

type Call = { id: string, kind: string, tool: string?, item: string?, args: any, chat: string? }
type Message = { seq: number, from: { id: string, name: string }, data: any, at: number }
type Tool = { name: string, run: (args: any, call: { chat: string? }) -> any }
type Item = { kind: string, id: string, label: string, run: (context: any) -> () }

local made: { [string]: any } = {}

return function(id: string): any
	local service = (_G :: any).zeron_service
	if service then
		return service(id)
	end
	if made[id] then
		return made[id]
	end
	local prefix = `plugin.{id}`
	local M = {}

	local building: string? = nil
	local spent: (at: string, ms: number) -> ()
	local capturing: { [string]: any }? = nil
	local NONE = {}
	local function unwrap(v: any): any
		local t = type(v)
		if t == "userdata" or t == "table" then
			local ok, get = pcall(function()
				return v.get
			end)
			if ok and type(get) == "function" then
				return v:get()
			end
		end
		return v
	end
	function M.read(name: string): any
		if building ~= nil then
			local raw: any = if capturing then capturing[name] else nil
			if raw == nil then
				local ok, value = pcall(ui.use_context, name, nil)
				raw = if ok and value ~= nil then value else NONE
				if capturing then
					capturing[name] = raw
				end
			end
			return if raw == NONE then nil else unwrap(raw)
		end
		if name == "route" then
			return ui.shared("zeron.route", { name = "home" }):get()
		elseif name == "appearance" then
			return ui.shared("zeron.appearance", "dark"):get()
		elseif name == "session" then
			return ui.shared("zeron.page_session", nil :: any):get()
		end
		return nil
	end

	local records = ui.shared(`{prefix}.records`, {} :: any)

	local function own_id(path: string): string
		local h = 5381
		for i = 1, #id do
			h = (h * 33 + string.byte(id, i)) % 2147483647
		end
		for i = 1, #path do
			h = (h * 33 + string.byte(path, i)) % 2147483647
		end
		return string.format("f%08x", h)
	end

	local function behind(kind: string, token: any): any
		if type(token) ~= "string" then
			return nil
		end
		local ok, found = pcall(ui.call_sync, `{prefix}.{kind}`, token)
		return if ok then found else nil
	end

	function M.context(name: string): any
		if name == "profile" then
			return table.clone((records:get() or {}).profile or {})
		end
		local value = M.read(name)
		if name == "panel" then
			if type(value) == "table" and type(value.page) == "table" then
				value = { page = { plugin = value.page.plugin, id = value.page.id } }
			else
				local session = M.read("session") or ui.shared("zeron.page_session", nil :: any):get()
				if session == nil then
					return nil
				end
				value = { id = value, session = session }
			end
		end
		if value == nil then
			return nil
		end
		local r = records:get() or {}
		if name == "session" or name == "message" or name == "project" then
			local found = (r[name .. "s"] or {})[value]
			local out = { id = value }
			for k, v in found or {} do
				out[k] = v
			end
			return out
		elseif name == "sessions" then
			local out = {}
			for _, sid in value do
				table.insert(out, M.context_of("session", sid))
			end
			return out
		elseif name == "panel_branch" or name == "panel_details" then
			local sid = if type(value) == "table" then value.session else nil
			if type(sid) ~= "string" then
				return nil
			end
			local s = (r.sessions or {})[sid] or {}
			return { session = sid, device = s.device, cwd = s.cwd, branch = s.branch }
		elseif name == "code" or name == "tex" then
			return behind("block", value)
		elseif name == "panel" then
			local panel = value
			local session, page = panel.session, panel.page
			panel.open_tab = function(tab: { kind: string, title: string, icon: string?, data: any? })
				ui.invoke(`{prefix}.open_tab`, {
					session = session,
					page = page,
					kind = tab.kind,
					title = tab.title,
					icon = tab.icon,
					data = if tab.data == nil then ui.null else tab.data,
				})
			end
			return panel
		elseif name == "file" then
			local f = if r.files_read then behind("file", value) else nil
			if type(f) == "table" and type(f.path) == "string" then
				return { id = f.path, path = f.path, name = f.name or (string.match(f.path, "([^/]+)$") or f.path) }
			end
			return { id = own_id(tostring(value)) }
		end
		return value
	end

	function M.live(name: string): () -> any
		local at, held = building, capturing
		M.read(name)
		return function(): any
			local was, was_capturing = building, capturing
			building, capturing = at, held
			local ok, value = pcall(M.context, name)
			building, capturing = was, was_capturing
			return if ok then value else nil
		end
	end

	function M.context_of(name: string, value: any): any
		local found = ((records:get() or {})[name .. "s"] or {})[value]
		local out = { id = value }
		for k, v in found or {} do
			out[k] = v
		end
		return out
	end

	local NEED = {}
	function M.need(name: string): any
		local found = M.context(name)
		if found == nil then
			error(setmetatable({ need = name }, NEED), 0)
		end
		return found
	end

	type Build = (props: any) -> Node
	type Place = { at: string, before: Build?, after: Build?, replace: Build?, fill: boolean? }
	local costs: { [string]: { builds: number, total: number, most: number } } = {}
	local frame = { at = -1, ms = 0, most = 0 }
	local telling = false
	local function tell()
		telling = false
		local places = {}
		for at, c in costs do
			table.insert(places, { at = at, builds = c.builds, mean_ms = c.total / c.builds, max_ms = c.most })
		end
		ui.invoke(`{prefix}.cost`, { places = places, frame_ms = frame.most })
	end
	function spent(at: string, ms: number)
		local c = costs[at] or { builds = 0, total = 0, most = 0 }
		c.builds += 1
		c.total += ms
		c.most = math.max(c.most, ms)
		costs[at] = c
		local now = ui.now()
		if now - frame.at > 16 then
			frame.at, frame.ms = now, 0
		end
		frame.ms += ms
		frame.most = math.max(frame.most, frame.ms)
		if not telling then
			telling = true
			ui.after(500, tell)
		end
	end

	local placed: { { at: string, how: string, ref: any } } = {}
	function M.place(p: Place)
		local inner = p.before or p.after or p.replace
		assert(inner ~= nil, "zeron.place needs before, after or replace")
		local here = ui.ref()
		table.insert(placed, { at = p.at, how = if p.before then "before" elseif p.after then "after" else "replace", ref = here })
		local Guard = ui.component(function(props: any): Node
			local captured: { [string]: any } = {}
			local function build(): Node
				local was, was_capturing = building, capturing
				building, capturing = p.at, captured
				local started = os.clock()
				local ok, node = pcall(inner, props)
				spent(p.at, (os.clock() - started) * 1000)
				building, capturing = was, was_capturing
				if ok then
					return ui.div { ref = here, w_full = p.fill, h_full = p.fill, node }
				end
				if type(node) == "table" and getmetatable(node) == NEED then
					ui.invoke(`{prefix}.problem`, { need = node.need, at = p.at })
				else
					ui.invoke(`{prefix}.problem`, { error = tostring(node), at = p.at })
				end
				return ui.div {}
			end
			local first = build()
			local states = {}
			for _, raw in captured do
				local t = type(raw)
				if raw ~= NONE and (t == "userdata" or t == "table") then
					local ok, get = pcall(function()
						return raw.get
					end)
					if ok and type(get) == "function" then
						local now = raw:get()
						local kind = type(now)
						if kind == "string" or kind == "number" or kind == "boolean" or now == nil then
							table.insert(states, raw)
						end
					end
				end
			end
			if #states == 0 then
				return first
			end
			local initial = true
			return ui.presence(function(): string
				local key = {}
				for _, st in states do
					table.insert(key, tostring(st:get()))
				end
				return table.concat(key, "\0")
			end, function(_key: string): Node
				if initial then
					initial = false
					return first
				end
				return build()
			end)
		end)
		local slot = string.match(p.at, "^slot:(.+)$")
		if slot then
			if p.replace then
				ui.invoke(`{prefix}.problem`, { error = "a slot is added to, not replaced", at = p.at })
				return
			end
			local ok, why = pcall(ui.contribute, slot, Guard {})
			if not ok then
				ui.invoke(`{prefix}.problem`, { error = tostring(why), at = p.at })
			end
			return
		end
		do
			local spec: { [string]: any } = { target = p.at }
			if p.before then
				spec.before = Guard {}
			elseif p.after then
				spec.after = Guard {}
			else
				spec.replace = Guard {}
			end
			local ok, why = pcall(ui.contribute, spec)
			if not ok then
				ui.invoke(`{prefix}.problem`, { error = tostring(why), at = p.at })
			end
		end
	end

	function M.slot(name: string, props: { [string]: any }?): Node
		return ui.slot(`{id}.{name}`, props or {})
	end

	local tab_kinds: { [string]: (tab: any) -> Node } = {}
	local tabs_placed = false
	function M.tab(kind: string, build: (tab: any) -> Node)
		tab_kinds[kind] = build
		if tabs_placed then
			return
		end
		tabs_placed = true
		M.place {
			at = `.plugin-tab.plugin-{id}`,
			fill = true,
			replace = function(): Node
				local tab = M.need("tab")
				local draw = tab_kinds[tab.kind]
				if not draw then
					error(`{id} has no tab kind {tab.kind}`)
				end
				return draw(tab)
			end,
		}
	end

	local pages: { [string]: (page: any) -> Node } = {}
	local pages_placed = false
	function M.page(page: { id: string, title: string | () -> string, icon: string?, build: (page: any) -> Node })
		pages[page.id] = page.build
		if type(page.title) == "function" then
			local title = page.title :: () -> string
			local said: string? = nil
			ui.effect(function()
				local now = title()
				if now ~= said then
					said = now
					ui.invoke(`{prefix}.add_page`, { id = page.id, title = now, icon = page.icon })
				end
			end)
		else
			ui.invoke(`{prefix}.add_page`, { id = page.id, title = page.title, icon = page.icon })
		end
		if pages_placed then
			return
		end
		pages_placed = true
		M.place {
			at = `.plugin-page.plugin-{id}`,
			fill = true,
			replace = function(): Node
				local shown = M.need("page")
				local draw = pages[shown.id]
				if not draw then
					error(`{id} has no page {shown.id}`)
				end
				return draw(shown)
			end,
		}
	end

	local github_heard = ui.shared(`{prefix}.github`, {} :: any)
	local watched: { [string]: number } = {}
	local asking = false
	local function ask_github()
		asking = false
		local list = {}
		for session, n in watched do
			if n > 0 then
				table.insert(list, session)
			end
		end
		table.sort(list)
		ui.invoke(`{prefix}.github_watch`, list)
	end
	local function soon()
		if not asking then
			asking = true
			ui.after(0, ask_github)
		end
	end
	M.github = {}
	function M.github.pr(url: string, refresh: boolean?): any
		return ui.call(`{prefix}.github_call`, { op = "pr", url = url, refresh = refresh == true })
	end
	function M.github.file_url(url: string, path: string): any
		return ui.call(`{prefix}.github_call`, { op = "file_url", url = url, path = path })
	end
	function M.github.comment(url: string, body: string): any
		return ui.call(`{prefix}.github_call`, { op = "comment", url = url, body = body })
	end
	function M.github.diff(url: string, refresh: boolean?, at: { head: string?, base: string? }?): any
		return ui.call(`{prefix}.github_call`, {
			op = "diff",
			url = url,
			refresh = refresh == true,
			headRefOid = if at and at.head then at.head else ui.null,
			baseRefOid = if at and at.base then at.base else ui.null,
		})
	end
	function M.github.at(session: string?, project: string?): any
		local function ask(fields: { [string]: any }): any
			fields.session = session or ui.null
			fields.project = project or ui.null
			return ui.call(`{prefix}.github_call`, fields)
		end
		local on = {}
		function on.pr(url: string, refresh: boolean?): any
			return ask({ op = "pr", url = url, refresh = refresh == true })
		end
		function on.diff(url: string, refresh: boolean?, at: { head: string?, base: string? }?): any
			return ask({
				op = "diff",
				url = url,
				refresh = refresh == true,
				headRefOid = if at and at.head then at.head else ui.null,
				baseRefOid = if at and at.base then at.base else ui.null,
			})
		end
		function on.comment(url: string, body: string): any
			return ask({ op = "comment", url = url, body = body })
		end
		function on.line_comment(url: string, where: { path: string, line: number, side: string?, commit: string }, body: string): any
			return ask({
				op = "line_comment",
				url = url,
				body = body,
				path = where.path,
				line = where.line,
				side = where.side or "RIGHT",
				commitId = where.commit,
			})
		end
		function on.reply(url: string, thread: string, body: string): any
			return ask({ op = "reply", url = url, thread = thread, body = body })
		end
		function on.resolve(url: string, thread: string, resolved: boolean): any
			return ask({ op = "resolve", url = url, thread = thread, resolved = resolved })
		end
		function on.file_url(url: string, path: string): any
			return ask({ op = "file_url", url = url, path = path })
		end
		return on
	end

	function M.github.repository(project: string): any
		return ui.call(`{prefix}.github_call`, { op = "repository", project = project })
	end
	function M.github.list(project: string?, repository: string, opts: { filter: string?, after: string?, refresh: boolean?, cached: boolean? }?): any
		local o = opts or {}
		return ui.call(`{prefix}.github_call`, {
			op = "list",
			project = project or ui.null,
			repository = repository,
			filter = o.filter or "authored",
			after = o.after or ui.null,
			refresh = o.refresh == true,
			cached = o.cached == true,
		})
	end

	function M.sessions(): { [string]: any }
		return (records:get() or {}).sessions or {}
	end

	function M.projects(): { [string]: any }
		return (records:get() or {}).projects or {}
	end

	function M.github.watch_pr(session: string): () -> any
		watched[session] = (watched[session] or 0) + 1
		soon()
		pcall(ui.on_cleanup, function()
			local n = (watched[session] or 1) - 1
			watched[session] = if n > 0 then n else nil
			soon()
		end)
		local mine = ui.computed(function(): any
			local pr = (github_heard:get() or {})[session]
			return if pr == false then nil else pr
		end)
		return function(): any
			return mine:get()
		end
	end

	function M.github.heard(): any
		return github_heard:get() or {}
	end

	function M.run(program: string, args: { string }?, opts: { cwd: string?, stdin: string?, timeout: number?, env: { [string]: string }? }?): any
		local o = opts or {}
		return ui.call(`{prefix}.run`, { program = program, args = args or {}, cwd = o.cwd, stdin = o.stdin, timeout = o.timeout, env = o.env })
	end

	M.db = {
		exec = function(sql: string, params: { any }?): any
			return ui.call(`{prefix}.db`, { op = "exec", sql = sql, params = params or {} })
		end,
		query = function(sql: string, params: { any }?): any
			return ui.call(`{prefix}.db`, { op = "query", sql = sql, params = params or {} })
		end,
	}

	local kept = ui.shared(`{prefix}.store`, {} :: any)
	function M.store(key: string, default: any): any
		local box = {}
		function box.get(_self: any): any
			local v = (kept:get() or {})[key]
			return if v == nil then default else v
		end
		function box.peek(_self: any): any
			local v = (kept:peek() or {})[key]
			return if v == nil then default else v
		end
		function box.set(_self: any, value: any)
			ui.invoke(`{prefix}.store_set`, { key = key, value = if value == nil then ui.null else value })
		end
		return box
	end

	local words = ui.shared(`{prefix}.locales`, {} :: any)
	local locale_shown = ui.shared("zeron.locale", "en")
	local function shown(): string
		local locale = locale_shown:get()
		return if type(locale) == "string" then locale else "en"
	end
	local formats: ((string, { [string]: any }?) -> string)? = nil
	local function format(msg: string, args: { [string]: any }?): string
		if not formats then
			local ok, locale = pcall(require, "@ds/locale")
			formats = if ok and type(locale) == "table" and locale.format then locale.format else function(m: string): string
				return m
			end
		end
		return (formats :: any)(msg, args)
	end
	function M.s(key: string, args: { [string]: any }?): string
		local all = words:get() or {}
		local locale: string? = shown()
		while locale and locale ~= "" do
			local these = all[locale]
			if these and these[key] then
				return format(these[key], args)
			end
			locale = string.match(locale, "^(.*)%-[^-]*$")
		end
		local english = all.en
		if english and english[key] then
			return format(english[key], args)
		end
		return key
	end
	function M.t(key: string, args: { [string]: any }?): () -> string
		return function(): string
			return M.s(key, args)
		end
	end

	local settings_now = ui.shared(`{prefix}.settings`, {} :: any)
	function M.settings(): { [string]: any }
		return table.clone(settings_now:get() or {})
	end
	function M.setting(key: string): any
		local box = {}
		function box.get(_self: any): any
			return (settings_now:get() or {})[key]
		end
		function box.peek(_self: any): any
			return (settings_now:peek() or {})[key]
		end
		return box
	end
	local setting_listeners: { (id: string, value: any, was: any) -> () } = {}
	local setting_seen: { [string]: any }? = nil
	local function tell_setting(key: string, value: any, was: any)
		for _, listen in setting_listeners do
			local ok, why = pcall(listen, key, value, was)
			if not ok then
				print(`{id}: a setting's listener failed: {why}`)
			end
		end
	end
	function M.set_status(key: string, status: { badge: string?, tone: string?, text: string? }?)
		ui.invoke(`{prefix}.setting_status`, { id = key, status = if status == nil then ui.null else status })
	end
	function M.on_setting(listen: (id: string, value: any, was: any) -> ())
		table.insert(setting_listeners, listen)
		if setting_seen ~= nil then
			return
		end
		setting_seen = table.clone(settings_now:peek() or {})
		ui.effect(function()
			local now = settings_now:get() or {}
			local was = setting_seen or {}
			setting_seen = table.clone(now)
			if next(was) == nil then
				return
			end
			for key, value in now do
				if was[key] ~= value then
					tell_setting(key, value, was[key])
				end
			end
			for key, value in was do
				if now[key] == nil then
					tell_setting(key, nil, value)
				end
			end
		end)
	end

	function M.every(seconds: number, run: () -> ()): () -> ()
		return ui.every(math.max(30, seconds) * 1000, function()
			local ok, why = pcall(run)
			if not ok then
				print(`{id}: an every() run failed: {why}`)
			end
		end)
	end

	local tools: { [string]: Tool } = {}
	local items: { [string]: Item } = {}

	local function answer(call: Call, ok: boolean, value: any)
		if ok then
			ui.invoke(`{prefix}.result`, { id = call.id, ok = true, value = if value == nil then ui.null else value })
		else
			ui.invoke(`{prefix}.result`, { id = call.id, ok = false, error = tostring(value) })
		end
	end

	local function where(): any
		local out = {}
		for _, p in placed do
			local regions = {}
			local ok, elements = pcall(function()
				return p.ref:elements()
			end)
			for _, e in (if ok then elements else {}) :: { any } do
				table.insert(regions, { x = e.x, y = e.y, w = e.width, h = e.height })
			end
			table.insert(out, { at = p.at, how = p.how, count = #regions, regions = regions })
		end
		return { placements = out }
	end

	local function run(call: Call)
		if call.kind == "where" then
			answer(call, true, where())
			return
		end
		if call.kind == "menu" then
			local item = items[call.item or ""]
			if item then
				local ok, why = pcall(item.run, call.args)
				if not ok then
					print(`{id}: {call.item} failed: {why}`)
				end
			end
			answer(call, true, nil)
			return
		end
		local tool = tools[call.tool or ""]
		if not tool then
			answer(call, false, `{id} has no tool {call.tool}`)
			return
		end
		ui.task(function()
			local ok, value = pcall(tool.run, call.args or {}, { chat = call.chat })
			answer(call, ok, value)
		end)
	end

	local calls = ui.shared(`{prefix}.calls`, {} :: { Call })
	local running = ui.state(`{prefix}.started`, {} :: { [string]: boolean })
	ui.effect(function()
		local now = calls:get()
		local started = table.clone(running:peek())
		local waiting: { [string]: boolean } = {}
		local fresh: { Call } = {}
		for _, call in now do
			waiting[call.id] = true
			if not started[call.id] then
				started[call.id] = true
				table.insert(fresh, call)
			end
		end
		for seen in started do
			if not waiting[seen] then
				started[seen] = nil
			end
		end
		running:set(started)
		for _, call in fresh do
			run(call)
		end
	end)

	function M.tool(tool: Tool)
		tools[tool.name] = tool
	end

	local function publish_items()
		local list = {}
		for _, item in items do
			table.insert(list, { kind = item.kind, id = item.id, label = item.label })
		end
		table.sort(list, function(a, b)
			return a.id < b.id
		end)
		ui.invoke(`{prefix}.menus`, list)
	end

	function M.menu(item: Item)
		items[item.id] = item
		publish_items()
	end

	function M.command(spec: { [string]: any })
		local named = table.clone(spec)
		named.id = `{id}/{spec.id}`
		ui.command(named)
	end

	local offered = ui.shared(`{prefix}.menu_items`, {} :: { any })
	function M.menu_entries(name: string, context: { [string]: any }?): { any }
		local kind = `{id}.{name}`
		local out: { any } = {}
		local heading: string? = nil
		for _, item in offered:peek() or {} do
			if item.kind == kind then
				if heading ~= item.plugin then
					heading = item.plugin
					table.insert(out, { heading = item.plugin_name })
				end
				local plugin, item_id = item.plugin, item.id
				table.insert(out, {
					label = item.label,
					on_select = function()
						ui.invoke(`{prefix}.menu_run`, { plugin = plugin, id = item_id, kind = kind, context = if context == nil then ui.null else context })
					end,
				})
			end
		end
		return out
	end

	local service_listeners: { [string]: { [string]: { (any, any) -> () } } } = {}
	local agent_listeners: { [string]: { event: string, opts: any, fn: (any, string) -> () } } = {}
	local function heard_event(message: any)
		local event = message.event
		if type(event) == "string" and string.sub(event, 1, 6) == "zeron:" then
			local wrapped = message.data or {}
			if wrapped.listener == "@notice" then
				local notice = (wrapped.data and wrapped.data.notice) or "A listener failed"
				ui.invoke(`{prefix}.problem`, { error = notice, at = "zeron.on" })
				return
			end
			local listener = agent_listeners[wrapped.listener or ""]
			if listener then
				local ok, why = pcall(listener.fn, wrapped.data, string.sub(event, 7))
				if not ok then
					print(`{id}: a {listener.event} listener failed: {why}`)
				end
			end
			return
		end
		local keys = { message.from and message.from.id or "" }
		if message.here then
			table.insert(keys, "@here")
		end
		for _, key in keys do
			local by_event = service_listeners[key]
			for _, listen in (by_event and by_event[message.event]) or {} do
				local ok, why = pcall(listen, message.data, message)
				if not ok then
					print(`{id}: a service event's listener failed: {why}`)
				end
			end
		end
	end

	local inbox = ui.shared(`{prefix}.inbox`, {} :: { Message })
	local listeners: { (Message) -> () } = {}
	local heard = 0
	ui.effect(function()
		local last = heard
		for _, message in inbox:get() do
			if message.seq > heard then
				heard = message.seq
				if (message :: any).event ~= nil then
					heard_event(message)
					continue
				end
				for _, listen in listeners do
					local ok, why = pcall(listen, message)
					if not ok then
						print(`{id}: a message's listener failed: {why}`)
					end
				end
			end
		end
		if heard > last then
			ui.invoke(`{prefix}.ack`, heard)
		end
	end)

	function M.on_message(listen: (Message) -> ())
		table.insert(listeners, listen)
	end

	function M.send(to: string, data: any): any
		return ui.call(`{prefix}.send`, { to = to, data = data })
	end

	function M.devices(): any
		return ui.shared("zeron.devices", {} :: { any })
	end

	function M.window(peek: boolean?): { shown: boolean, active: boolean }
		local ok, shown, active = pcall(function(): (any, any)
			local s, a = ui.shared("zgx.window.shown", true), ui.shared("zgx.window.active", true)
			if peek then
				return s:peek(), a:peek()
			end
			return s:get(), a:get()
		end)
		if not ok then
			return { shown = true, active = true }
		end
		return { shown = shown ~= false, active = active ~= false }
	end

	local services: { [string]: any } = {}
	function M.service(device: string?): any
		local key = device or "@here"
		if services[key] then
			return services[key]
		end
		local service = {}
		function service.call(_self: any, method: string, args: any?, opts: { timeout: number? }?): any
			return ui.call(`{prefix}.service_call`, {
				device = device or ui.null,
				method = method,
				args = if args == nil then ui.null else args,
				timeout = (opts and opts.timeout) or ui.null,
			})
		end
		function service.on(_self: any, event: string, fn: (any, any) -> ()): () -> ()
			local by_event = service_listeners[key] or {}
			service_listeners[key] = by_event
			local list = by_event[event] or {}
			by_event[event] = list
			table.insert(list, fn)
			if device then
				ui.call(`{prefix}.service_call`, { device = device, method = "@watch", args = ui.null, timeout = ui.null })
					:after(nil, function(why)
						print(`{id}: watching {device}'s service: {why}`)
					end)
			end
			return function()
				local i = table.find(list, fn)
				if i then
					table.remove(list, i)
				end
			end
		end
		services[key] = service
		return service
	end

	local function agents(op: string, args: any?, device: string?): any
		return ui.call(`{prefix}.agents`, {
			op = op,
			args = if args == nil then {} else args,
			device = device or ui.null,
		})
	end

	function M.usage(opts: { provider: string?, device: string? }?): any
		local o = opts or {}
		return agents("usage", { provider = o.provider }, o.device)
	end

	function M.usage_refresh(opts: { device: string? }?): any
		return agents("usage_refresh", {}, opts and opts.device)
	end

	function M.accounts(opts: { provider: string?, device: string? }?): any
		local o = opts or {}
		return agents("accounts", { provider = o.provider }, o.device)
	end

	function M.switch_account(s: { provider: string, account: string, when_idle: boolean?, device: string? }): any
		return agents("switch_account", { provider = s.provider, account = s.account, when_idle = s.when_idle }, s.device)
	end

	function M.pin_account(s: { provider: string, chat: string, account: string?, device: string? }): any
		return agents("pin_account", { provider = s.provider, chat = s.chat, account = s.account }, s.device)
	end

	function M.pins(opts: { provider: string?, device: string? }?): any
		local o = opts or {}
		return agents("pins", { provider = o.provider }, o.device)
	end

	function M.models(harness: string, opts: { device: string? }?): any
		return agents("models", { harness = harness }, opts and opts.device)
	end

	function M.chat_model(chat: string): any
		return agents("chat_model", { chat = chat })
	end

	function M.set_model(s: { chat: string, model: string?, effort: string?, options: { [string]: string }? }): any
		return agents("set_model", { chat = s.chat, model = s.model, effort = s.effort, options = s.options })
	end

	function M.set_default_model(s: { harness: string, model: string, effort: string? }): any
		return agents("set_default_model", { harness = s.harness, model = s.model, effort = s.effort })
	end

	function M.send_message(s: { chat: string, text: string, attachments: { string }?, mode: string? }): any
		return agents("send_message", { chat = s.chat, text = s.text, attachments = s.attachments, mode = s.mode })
	end

	function M.new_chat(s: { prompt: string, device: string?, project: string?, harness: string?, model: string?, effort: string?, cwd: string?, access: string? }): any
		return agents("new_chat", {
			prompt = s.prompt,
			device = s.device,
			project = s.project,
			harness = s.harness,
			model = s.model,
			effort = s.effort,
			cwd = s.cwd,
			access = s.access,
		})
	end

	function M.answer(s: { chat: string, answers: any, request: string? }): any
		return agents("answer", { chat = s.chat, answers = s.answers, request = s.request })
	end

	local next_listener = 0
	local function listen_all()
		local list = {}
		for key, l in agent_listeners do
			table.insert(list, { key = key, event = l.event, opts = l.opts })
		end
		ui.call(`{prefix}.agents`, { op = "listen", args = {}, device = ui.null, listeners = list })
			:after(nil, function(why)
				print(`{id}: listening for Zeron's events: {why}`)
			end)
	end
	function M.on(event: string, fn: (any, string) -> (), opts: { [string]: any }?): () -> ()
		assert(type(event) == "string" and event ~= "", "zeron.on(event, fn)")
		assert(type(fn) == "function", "zeron.on(event, fn)")
		next_listener += 1
		local key = `w{next_listener}`
		agent_listeners[key] = { event = event, opts = opts or {}, fn = fn }
		listen_all()
		return function()
			if agent_listeners[key] then
				agent_listeners[key] = nil
				listen_all()
			end
		end
	end

	function M.reason(err: any): string
		local text = tostring(err)
		return string.match(text, "^([%a_]+):") or string.match(text, "^([%a_]+)$") or "failed"
	end

	function M.open(route: any)
		ui.invoke("zeron.open", route)
	end

	function M.notify(n: { title: string, body: string?, session: string? }): any
		return ui.call(`{prefix}.notify`, { title = n.title, body = n.body or "", session = n.session or ui.null })
	end

	function M.open_url(url: string)
		ui.invoke(`{prefix}.open_url`, url)
	end

	function M.compose(text: string, opts: { replace: boolean?, session: string? }?)
		if opts and (opts.replace or opts.session) then
			ui.invoke("zeron.compose.insert", { text = text, replace = opts.replace == true, session = opts.session or ui.null })
		else
			ui.invoke("zeron.compose.insert", text)
		end
	end

	function M.compose_comment(c: { file: string, line: number, note: string, to: number?, side: string?, snippet: string?, key: string?, session: string? })
		ui.invoke(`{prefix}.compose_comment`, {
			file = c.file,
			line = c.line,
			note = c.note,
			to = c.to or ui.null,
			side = c.side or ui.null,
			snippet = c.snippet or ui.null,
			key = c.key or ui.null,
			session = c.session or ui.null,
		})
	end

	local composed = ui.shared(`{prefix}.composed`, {} :: { [string]: any })
	function M.composed(): { [string]: { session: string?, hovered: boolean } }
		return composed:get() or {}
	end

	local draft: any = nil
	function M.draft(): { session: string?, text: string, attachments: { { kind: string, name: string } } }?
		draft = draft or ui.shared("zeron.draft", nil :: any)
		return draft:get()
	end

	function M.take_draft(key: string)
		ui.invoke(`{prefix}.draft`, { op = "take", key = key })
	end

	function M.put_draft(key: string)
		ui.invoke(`{prefix}.draft`, { op = "put", key = key })
	end

	function M.swap_draft(key: string)
		ui.invoke(`{prefix}.draft`, { op = "swap", key = key })
	end

	function M.drop_draft(key: string)
		ui.invoke(`{prefix}.draft`, { op = "drop", key = key })
	end

	local drafts = ui.shared(`{prefix}.drafts`, {} :: { [string]: any })
	function M.drafts(): { [string]: { session: string?, text: string, attachments: { { kind: string, name: string } }, at: number } }
		return drafts:get() or {}
	end

	function M.draft_of(session: string): any
		return ui.call(`{prefix}.draft_of`, session)
	end

	function M.toast(text: string)
		ui.invoke(`{prefix}.toast`, text)
	end

	made[id] = M
	return M
end
