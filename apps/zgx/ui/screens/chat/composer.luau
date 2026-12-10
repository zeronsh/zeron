-- The window's one composer, wired: it travels between a new chat (lifted to a little over the page's middle, opened out, its menus below) and a session (docked a

local ds = require("@ds")
local Draft = require("@ds/draft_text")
local Dictation = require("@app/screens/chat/dictation")
local motion = require("@ds/motion")
local Placement = require("@app/screens/chat/composer_place")
local T = require("@ds/transcript")
local prefs = require("@app/screens/settings/prefs")
local store = require("@app/screens/chat/store")
local lanes = require("@app/screens/chat/lanes")
local route = require("@app/screens/shell/route")
local art = require("@app/screens/shell/art")
local shared = require("@app/screens/chat/shared")
local sessions = require("@account/sessions")
local cloud = require("@account/cloud")
local LinkNotice = require("@app/screens/chat/link_notice")
local CloudTray = require("@app/screens/chat/cloud_tray")
local Held = require("@app/screens/chat/held")
local CardHold = require("@app/screens/chat/card_hold")
local CloudMachine = require("@app/screens/chat/cloud_machine")
local Where = require("@app/screens/chat/where")
local Warm = require("@app/screens/chat/warm")
local DropOverlay = require("@ds/drop_overlay")
local Asks = require("@app/screens/chat/asks")
local Invocations = require("@app/screens/chat/invocations")
local ZeronCommands = require("@app/screens/chat/zeron_commands")
local Appshots = require("@app/screens/chat/appshots")
local Carried = require("@app/screens/chat/carried")
local ComposerAtoms = require("@ds/composer_atoms")
local Completions = require("@app/screens/chat/completions")

local DOCK: SpringOptions = { stiffness = 730, damping = 54 }
local Dock = require("@app/screens/chat/dock")
local FOOT = Dock.GAP
-- What a command tray keeps from the page's top.
local TRAY_MARGIN = 8

local defaults = ui.persist("chat_new_defaults", {
	model = nil :: string?,
	effort = nil :: string?,
	fast = false,
	options = nil :: { [string]: string }?,
	access = "full" :: string?,
	plan = false,
	checkout = "worktree" :: string?,
	device = nil :: string?,
	project = nil :: string?,
	branch = nil :: string?,
})
local NONE: { [string]: any } = { fast = false, options = {}, plan = false }

local plugin_default_seen = ui.persist("chat_new_defaults_plugin", 0)

local FIELDS = { "model", "effort", "fast", "options", "access", "plan" }
local WHERE = { "checkout", "device", "project", "branch" }
local DRAFTED: { [string]: boolean } = { model = true, effort = true, fast = true, options = true }
local function default_of(models: { any }, harness: string?): any
	local first = nil
	for _, m in models do
		local h = harness or m.harness
		harness = h
		if m.harness == h then
			if m.default then
				return m
			end
			first = first or m
		end
	end
	return first
end
local function equal(a: any, b: any): boolean
	if type(a) == "table" or type(b) == "table" then
		local x: { [string]: any } = if type(a) == "table" then a else {}
		local y: { [string]: any } = if type(b) == "table" then b else {}
		for k, v in x do
			if y[k] ~= v then
				return false
			end
		end
		for k, v in y do
			if x[k] ~= v then
				return false
			end
		end
		return true
	end
	return a == b
end
local function same_pick(a: { [string]: any }?, b: { [string]: any }?): boolean
	if a == nil or b == nil then
		return a == b
	end
	for k in DRAFTED do
		if not equal(a[k], b[k]) then
			return false
		end
	end
	return true
end
local TRAY = ui.state("chat_tray", nil :: ("todos" | "tasks" | "queue")?)

-- `panel_on_home = false`: a layout whose panel doesn't open on a new chat, so
-- what the composer picks there isn't the route's project.
local function Composer(props: { panel_on_home: boolean? }?): Node
	-- The session shown, or nil on a new chat.
	local session_id = ui.computed(function(): string?
		local now = route.current:get()
		return if now.name == "session" then now.session else nil
	end)
	local function new_chat(): boolean
		return session_id:get() == nil
	end
	local slide_to: string? = nil
	local form_new = ui.state("chat_composer_form_new", session_id:peek() == nil)
	form_new:set(session_id:peek() == nil)
	local snap = ui.state("chat_composer_snap", 0)
	local place_snap = ui.state("chat_composer_place_snap", true)
	-- The page's width, for where the composer lands as a column glides
	-- beside it.
	local page_w = ui.state("chat_page_w", 0)
	-- Whether its model picker is open: the composer is held where it is
	-- while it is (the picker hangs from its chip; a new chat's composer,
	-- re-centring as its draft grows or shrinks, moved the chip and the
	-- picker with it on every frame of its glide), and goes to its place
	-- as the picker closes.
	local model_open = ui.state("chat_model_open", false)
	local function shown_new(): boolean
		return form_new:get()
	end
	local function open(): store.Session?
		local s = store.session:get()
		local id = session_id:get()
		if s and id and s.id == id and s.state == "ready" then
			return s
		end
		return nil
	end

	local model = ui.state("chat_model", nil :: string?)
	local effort = ui.state("chat_effort", nil :: string?)
	local fast = ui.state("chat_fast", false)
	local options = ui.state("chat_options", {} :: { [string]: string })
	local access = ui.state("chat_access", "full" :: string?)
	local plan = ui.state("chat_plan", false)
	local device = ui.state("chat_device", nil :: string?)
	local checkout = ui.state("chat_checkout", "worktree" :: string?)
	local branch = ui.state("chat_branch", nil :: string?)
	local project = ui.state("chat_project", nil :: string?)
	local machine_size = ui.state("chat_machine", nil :: string?)
	local fixed_size = ui.state("chat_fixed_machine", nil :: string?)
	local reach = ui.state("chat_reach", nil :: string?)
	local locals: { [string]: State<any> } =
		{ model = model, effort = effort, fast = fast, options = options, access = access, plan = plan }

	local applied: { [string]: any } = {}
	local was = ui.state("chat_composer_was", "?" :: string?)
	ui.effect(function()
		local id = session_id:get()
		local s = open()
		ui.batch(function()
			if id == nil then
				if was:peek() ~= nil then
					local d = defaults:peek()
					for _, k in FIELDS do
						local v = (d :: any)[k]
						if v == nil then
							v = NONE[k]
						end
						if not equal(locals[k]:peek(), v) then
							locals[k]:set(v)
						end
					end
					checkout:set(d.checkout)
					branch:set(d.branch)
					device:set(route.take_device() or d.device)
					local asked = route.take_project()
					project:set(if asked then asked.project elseif d.project ~= nil then d.project else route.current:peek().project)
				end
			elseif s then
				local all_picks = shared.picks:peek()
				local raw_pick = all_picks[id]
				if raw_pick then
					local any_kept = false
					for k in DRAFTED do
						local pv = raw_pick[k]
						if pv ~= nil then
							local own = (s :: any)[k]
							if not equal(own, pv) and not (pv == false and own == nil) then
								any_kept = true
								break
							end
						end
					end
					if not any_kept then
						local next = table.clone(all_picks)
						next[id] = nil
						shared.picks:set(next)
						raw_pick = nil
					end
				end
				local pick = raw_pick or {}
				for _, k in FIELDS do
					local v = (s :: any)[k]
					if DRAFTED[k] and pick[k] ~= nil then
						v = pick[k]
					end
					if v ~= nil and not equal(locals[k]:peek(), v) then
						locals[k]:set(v)
					elseif v == nil and (k == "model" or k == "effort") and locals[k]:peek() ~= nil then
						locals[k]:set(nil)
					end
					applied[k] = if v ~= nil then v else locals[k]:peek()
				end
				if s.device and device:peek() ~= s.device then
					device:set(s.device)
				end
				if s.project and project:peek() ~= s.project then
					project:set(s.project)
				end
			end
		end)
		if was:peek() ~= id then
			was:set(id)
		end
	end)
	local plugin_default = ui.shared("plugins.new_chat_model", nil :: any)
	ui.effect(function()
		local asked = plugin_default:get()
		if type(asked) ~= "table" or type(asked.model) ~= "string" then
			return
		end
		local seq = tonumber(asked.seq) or 0
		if seq <= plugin_default_seen:peek() then
			return
		end
		plugin_default_seen:set(seq)
		local d = table.clone(defaults:peek()) :: any
		d.model = asked.model
		d.effort = asked.effort
		defaults:set(d)
		if session_id:peek() == nil then
			ui.batch(function()
				locals.model:set(asked.model)
				if asked.effort ~= nil then
					locals.effort:set(asked.effort)
				end
			end)
		end
	end)
	ui.effect(function()
		local pick = route.project_pick:get()
		if pick == nil or session_id:peek() ~= nil or was:peek() ~= nil then
			return
		end
		local asked = route.take_project()
		if asked and project:peek() ~= asked.project then
			project:set(asked.project)
		end
	end)
	ui.effect(function()
		local pick = route.device_pick:get()
		if pick == nil or session_id:peek() ~= nil or was:peek() ~= nil then
			return
		end
		local d = route.take_device()
		ui.batch(function()
			local p = route.current:peek().project
			if project:peek() ~= p then
				project:set(p)
			end
			if d and device:peek() ~= d then
				device:set(d)
			end
		end)
	end)
	ui.effect(function()
		local picked: { [string]: any } = {}
		for _, k in FIELDS do
			picked[k] = locals[k]:get()
		end
		local where: { [string]: any } = {
			checkout = checkout:get(),
			device = device:get(),
			project = project:get(),
			branch = branch:get(),
		}
		local id = session_id:peek()
		if id == nil then
			if was:peek() ~= nil then
				return
			end
			local d = table.clone(defaults:peek()) :: any
			local changed = false
			for _, k in FIELDS do
				local v = picked[k]
				if not equal(d[k], v) then
					d[k] = v
					changed = true
				end
			end
			for _, k in WHERE do
				if d[k] ~= where[k] then
					d[k] = where[k]
					changed = true
				end
			end
			if changed then
				defaults:set(d)
			end
			return
		end
		local s = store.session:peek()
		if not s or s.id ~= id or s.state ~= "ready" then
			return
		end
		local pick: { [string]: any } = {}
		local picking = false
		for k in DRAFTED do
			local v = picked[k]
			local own = (s :: any)[k]
			if v ~= nil and not equal(own, v) and not (v == false and own == nil) then
				pick[k] = v
				picking = true
			end
		end
		local all = shared.picks:peek()
		local was_pick = all[id]
		local same = (was_pick == nil) == not picking
		if same and was_pick then
			for k in DRAFTED do
				if not equal(was_pick[k], pick[k]) then
					same = false
				end
			end
		end
		if not same then
			local next = table.clone(all)
			next[id] = if picking then pick else nil
			shared.picks:set(next)
		end
		local patch: { [string]: any } = {}
		local any_change = false
		for k, v in picked do
			if not DRAFTED[k] and v ~= nil and applied[k] ~= v and (s :: any)[k] ~= v then
				patch[k] = v
				applied[k] = v
				any_change = true
			end
		end
		if any_change then
			if patch.model then
				for _, m in store.catalog:peek().models do
					if m.value == patch.model then
						patch.harness = m.harness
						break
					end
				end
			end
			store.configure(id, patch)
		end
	end)

	local catalog_device = ui.state("chat_catalog_device", nil :: string?)
	local function run_device(): string?
		local d = device:get()
		if d == nil and session_id:get() == nil then
			local p = route.project:get()
			d = if p then p.device else nil
		end
		return d
	end
	local function shows_catalog_of(d: string?): boolean
		local shown = (store.catalog:get() :: any).device
		return shown == d or (shown == nil and (d == nil or d == sessions.now:get().here))
	end
	ui.effect(function()
		local d = run_device()
		if d ~= catalog_device:peek() then
			catalog_device:set(d)
			store.catalog_on(d)
		end
	end)
	ui.effect(function()
		local cat = store.catalog:get()
		if session_id:get() ~= nil then
			return
		end
		local d = run_device()
		if d == Where.CLOUD then
			if (cat :: any).device ~= Where.CLOUD then
				return
			end
		elseif (cat :: any).complete ~= true or not shows_catalog_of(d) then
			return
		end
		local picked = model:peek()
		for _, m in cat.models do
			if m.value == picked then
				return
			end
		end
		local first = default_of(cat.models)
		if first then
			model:set(first.value)
			if first.effort then
				effort:set(first.effort)
			end
		end
	end)
	local where = Where.bind {
		device = device,
		project = project,
		checkout = checkout,
		branch = branch,
		active = new_chat,
	}
	local function machine_choices(): { CloudMachine.SizeChoice }
		return CloudMachine.size_choices(cloud.machines(), cloud.machine())
	end
	local seen_default: string? = nil
	ui.effect(function()
		local default = cloud.machine()
		local size = CloudMachine.size_for(cloud.machines(), if default == seen_default then machine_size:peek() else nil, default)
		seen_default = default
		if machine_size:peek() ~= size then
			machine_size:set(size)
		end
	end)
	local warm = Warm.bind {
		session = function(): string?
			return session_id:get()
		end,
		text = shared.text,
		owner = shared.owner,
		request = function(): any?
			if not new_chat() then
				return nil
			end
			local req = {
				model = model:get(),
				effort = effort:get(),
				fast = fast:get(),
				options = options:get(),
				access = access:get(),
				plan = plan:get(),
			}
			device:get()
			project:get()
			checkout:get()
			branch:get()
			if where.blocked:peek() then
				return nil
			end
			local p = where.plan()
			if p.cloud or p.worktree then
				return nil
			end
			local here = (sessions.now:peek() :: any).here
			if p.device ~= nil and p.device ~= here then
				return nil
			end
			for _, m in store.catalog:get().models do
				if m.value == req.model then
					(req :: any).harness = m.harness
					break
				end
			end
			if (req :: any).harness == nil then
				return nil
			end
			(req :: any).cwd = p.cwd;
			(req :: any).device = p.device
			return req
		end,
	}
	-- (A new chat's project, for what follows the route: its panel.)
	if not props or props.panel_on_home ~= false then
		ui.effect(function()
			if new_chat() then
				local id = project:get()
				if route.new_chat_project:peek() ~= id then
					route.new_chat_project:set(id)
				end
			end
		end)
	end

	local running = ui.computed(function(): boolean
		local s = open()
		return s ~= nil and s.running == true
	end)
	local own_notice = ui.state("chat_own_notice", nil :: any)
	local card_held, resume_card = CardHold.bind(function(): string?
		return session_id:get()
	end, function()
		own_notice:set { tone = "danger", key = "chat.composer.didnt_resume", dismissable = true }
	end)
	local function foot_lane(id: string?): string?
		local lane = string.match(shared.at_foot:peek(), "^lane%.(.+)$")
		return if lane and id and lane == `split-{id}` then lane else nil
	end
	local asks = Asks.bind {
		id = function(): string?
			return session_id:peek()
		end,
		name = function(): string?
			local lane = foot_lane(session_id:peek())
			return if lane then `lane.{lane}` else nil
		end,
		session = open,
		chosen = shared.chosen,
		asked = ui.state("chat_asked_by", nil :: any),
		say = function(tone: string, key: string)
			own_notice:set { tone = tone, key = key, dismissable = true }
		end,
	}
	local ask, queue = asks.ask, asks.queue
	local tasks = ui.computed(function(): { any }
		local out: { any } = {}
		local shown = store.session:get()
		local id = session_id:get()
		if shown and id and shown.id == id then
			out = lanes.tasks(id)
		end
		local first_ended = #out + 1
		for i, t in out do
			if t.ended then
				first_ended = i
				break
			end
		end
		for _, t in asks.tasks:get() do
			table.insert(out, first_ended, t)
			first_ended += 1
		end
		return out
	end)
	local notice_for = ui.state("chat_notice_for", "?")
	ui.effect(function()
		local id = session_id:get() or ""
		if notice_for:peek() ~= id then
			notice_for:set(id)
			own_notice:set(nil)
		end
	end)
	local machine = CloudTray.bind {
		chat = function(): string?
			return session_id:get()
		end,
		device = function(): string?
			local s = open()
			return s and s.device
		end,
		running = function(): boolean
			return running:get()
		end,
		queue = function(): { any }
			return queue:get()
		end,
		waiting = function(): { any }?
			local s = open()
			return s and s.waiting
		end,
		retry = function(message: string?)
			local id = session_id:peek()
			if id and message then
				store.retry(id, message)
			end
		end,
		sending = function(): boolean
			return CloudMachine.sending_last(store.messages)
		end,
	}
	local outbox = ui.computed(function(): { any }?
		local s = open()
		return s and s.waiting
	end)
	local removes_held = ui.state("chat_removes_held", nil :: { chat: string, can: boolean }?)
	ui.effect(function()
		local chat = session_id:get()
		if not chat or not CloudMachine.has_outbox(outbox:get()) then
			return
		end
		local known = removes_held:peek()
		if known and known.chat == chat then
			return
		end
		removes_held:set({ chat = chat, can = false })
		store.remove_held(chat, "zgx-asks-whether-it-can"):after(function()
			if session_id:peek() == chat then
				removes_held:set({ chat = chat, can = true })
			end
		end, function(err: any)
			local m = if type(err) == "table" and err.message then tostring(err.message) else tostring(err)
			if m ~= "unsupported" and session_id:peek() == chat then
				removes_held:set(nil)
			end
		end)
	end)
	local function can_remove_held(): boolean
		local known = removes_held:get()
		return known ~= nil and known.chat == session_id:get() and known.can
	end
	local shown_queue = ui.computed(function(): { any }
		local out: { any } = {}
		local now = machine.now()
		for _, q in queue:get() do
			if q.at and now - q.at > CloudMachine.LONG_WAIT then
				local row = table.clone(q)
				row.age = CloudMachine.age_words(now - q.at)
				table.insert(out, row)
			else
				table.insert(out, q)
			end
		end
		local reason = machine.hold_reason()
		for _, h in Held.of(session_id:get()) do
			table.insert(out, {
				id = Held.PREFIX .. h.id,
				text = h.text,
				waiting = if h.refused and not reason then nil else CloudMachine.held_label(reason),
			})
		end
		for _, row in CloudMachine.outbox_rows(outbox:get(), can_remove_held()) do
			table.insert(out, row)
		end
		return out
	end)
	local function release(chat: string, id: string)
		local e = Held.remove(chat, id)
		if not e then
			return
		end
		store.send(e.req :: any):after(function() end, function()
			local back = table.clone(e)
			back.refused = true
			Held.add(chat, back)
			own_notice:set { tone = "danger", key = "chat.composer.didnt_send", dismissable = true }
		end)
	end
	ui.effect(function()
		local chat = session_id:get()
		if not chat or machine.hold_reason() ~= nil or machine.session() == nil then
			return
		end
		for _, e in Held.of(chat) do
			if not e.refused then
				release(chat, e.id)
			end
		end
	end)
	local notice = ui.computed(function(): any
		local mine = own_notice:get()
		if mine then
			if mine.key then
				local said = table.clone(mine)
				said.text = ui.t(mine.key):get()
				return said
			end
			return mine
		end
		local why = where.blocked:get()
		if why then
			return { tone = "warning", text = why }
		end
		local s = open()
		if s and s.notice then
			return s.notice
		end
		local host_unreachable, host = false, nil
		if s and s.device and s.device ~= sessions.here:get() then
			for _, d in sessions.devices:get() or {} do
				if d.id == s.device then
					host_unreachable, host = d.online == false, d.name
					break
				end
			end
		end
		local intent = Draft.has_text(shared.text) or #shared.cargo:get() > 0 or #queue:get() > 0
		return LinkNotice.of {
			connection = sessions.connection:get(),
			cloud = machine.cloud_link(intent),
			host_unreachable = host_unreachable,
			host = host,
			intent = intent,
		}
	end)

	local looked_up = ui.state("chat_catalog_asked", false)
	ui.on_mount(function()
		if store.catalog:peek().state ~= "ready" and not looked_up:peek() then
			looked_up:set(true)
			store.load_catalog()
		end
	end)
	ui.effect(function()
		local c = store.catalog:get()
		if session_id:get() == nil and c.state == "ready" and model:get() == nil and #c.models > 0 then
			local first = default_of(c.models)
			model:set(first.value)
			effort:set(first.effort)
		end
	end)

	local function agent(): string?
		return Completions.agent_of(model:get(), if session_id:get() then open() else nil)
	end
	local function invocation_target(): Invocations.Target?
		local id = session_id:get()
		if id then
			local s = store.session:get()
			return { chat = id, device = if s and s.id == id then s.device else nil }
		end
		local p = route.project:get()
		if not p then
			return nil
		end
		local target: Invocations.Target = { space = p.id :: string, device = p.device :: string? }
		return target
	end
	local completions = Completions.bind {
		key = "chat",
		text = shared.text,
		agent = agent,
		target = invocation_target,
		files = function(): any
			local id = session_id:peek()
			if id then
				local s = store.session:peek()
				return { chat = id, device = if s and s.id == id then s.device else nil }
			end
			local p = route.project:peek()
			return if p then { space = p.id, device = p.device } else nil
		end,
		in_chat = function(): boolean
			return session_id:get() ~= nil
		end,
		run = function(name: string)
			ZeronCommands.run(name, session_id:peek())
		end,
		cargo = function(): { any }
			return shared.cargo:get()
		end,
		chat = function(): string?
			return session_id:get()
		end,
	}

	local editing = ui.state("chat_editing", nil :: { item: string, aside: string, aside_cargo: { any }?, aside_atoms: { any }? }?)
	local edits = Asks.queue_edits {
		id = function(): string?
			return session_id:peek()
		end,
		text = shared.text,
		atoms = shared.atoms,
		editing = editing,
		focus = function()
			shared.focus:add(1)
		end,
		say = function(tone: string, key: string)
			own_notice:set { tone = tone, key = key, dismissable = true }
		end,
		cargo = function(): { any }
			return shared.cargo:peek()
		end,
		set_cargo = function(list: { any })
			shared.cargo:set(list)
		end,
	}
	local end_edit = edits.finish
	ui.effect(function()
		local key = session_id:get() or ""
		if shared.showing() == key then
			return
		end
		if editing:peek() then
			end_edit("cancel")
		end
		shared.show(key)
	end)

	local arrived = ui.state("chat_composer_arrived", "?")
	ui.effect(function()
		local now = route.current:get()
		local pane = route.chat:get().session
		local chat = now.name == "session" or now.name == "home"
		local project = if now.name == "home" then now.project or "" else ""
		local at = `{now.name}|{now.session or ""}|{project}|{pane or ""}`
		if arrived:peek() == at then
			return
		end
		if route.take_keys_kept() or not chat then
			arrived:set(at)
			return
		end
		ui.after(0, function()
			if arrived:peek() == at then
				return
			end
			arrived:set(at)
			shared.focus:add(1)
		end)
	end)

	local function send(text: string)
		if editing:peek() then
			end_edit("commit")
			return
		end
		local zeron = completions.command_of(shared.text:peek())
		if zeron then
			ui.batch(function()
				shared.text:set("")
				shared.atoms:set({})
			end)
			ZeronCommands.run(zeron, session_id:peek())
			return
		end
		local typed, carried, raw_draft, raw_atoms = shared.take()
		local pack = Carried.pack(carried, typed, text)
		local attachments = pack.attachments
		local words = Carried.settle(Invocations.encode(if pack.typed ~= "" then pack.typed else text), carried)
		local text_out = Carried.text(words, pack)
		local id = session_id:peek()
		own_notice:set(nil)
		if id then
			local pick = shared.picks:peek()[id]
			local req: { [string]: any } = { session = id, text = text_out, attachments = attachments, appshots = Appshots.of_cargo(carried) }
			if pick then
				for k, v in pick do
					req[k] = v
				end
				if pick.model then
					for _, m in store.catalog:peek().models do
						if m.value == pick.model then
							req.harness = m.harness
							break
						end
					end
					if not req.harness then
						req.harness = string.match(pick.model, "^([^/]+)/")
					end
				end
			end
			local function deliver(message_id: string?)
				local queued = message_id == nil
				req.message_id = message_id
				store.send(req :: any):after(function()
					if not queued and (req.model or req.effort or req.fast ~= nil or req.options) then
						local all = table.clone(shared.picks:peek())
						if same_pick(all[id], pick) then
							all[id] = nil
							shared.picks:set(all)
						end
					end
				end, function(e: any)
					own_notice:set { tone = "danger", key = "chat.composer.didnt_send", dismissable = true }
					if shared.text:peek() == "" then
						ComposerAtoms.apply(shared.text, shared.atoms, if #raw_atoms > 0 then raw_draft else text_out, raw_atoms)
					end
					shared.restore_cargo_of(id, carried)
				end)
			end
			if machine.hold_reason() then
				Held.add(id, { id = store.new_id(), at = os.time(), text = words, req = req })
				return
			end
			if running:peek() then
				deliver(nil)
				return
			end
			local mid = store.new_id()
			local catalog = store.catalog:peek()
			local from_h = T.session_harness(catalog, store.session:peek())
			local sw = T.switch_row(catalog, from_h, req.harness, mid)
			local lane = foot_lane(id)
			local lists = { store.messages }
			if lane then
				table.insert(lists, lanes.view(lane).messages)
			end
			T.send(function()
				for _, list in lists do
					if list:index_of("id", mid) == nil then
						if sw and list:len() > 0 then
							local tail = list:at(list:len())
							if (not tail or tail.role ~= "switch") and list:index_of("id", sw.id) == nil then
								list:push(sw)
							end
						end
						list:push {
							id = mid,
							role = "user",
							text = words,
							attachments = Carried.shown(pack),
							waiting = "sending",
						}
					end
				end
				deliver(mid)
			end, mid, if lane then `lane.{lane}` else nil)
			return
		end
		local req: store.Request = {
			text = text_out,
			attachments = attachments,
			appshots = Appshots.of_cargo(carried),
			project = project:peek(),
			device = device:peek(),
			checkout = checkout:peek(),
			branch = branch:peek(),
			model = model:peek(),
			effort = effort:peek(),
			fast = fast:peek(),
			options = options:peek(),
			access = access:peek(),
			plan = plan:peek(),
		}
		for _, m in store.catalog:peek().models do
			if m.value == req.model then
				req.harness = m.harness
				break
			end
		end
		if where.blocked:peek() then
			return
		end
		local plan = where.plan()
		local failed = function(why: string?)
			own_notice:set { tone = "danger", text = why, key = if why then nil else "chat.composer.didnt_start", dismissable = true }
			if shared.text:peek() == "" then
				ComposerAtoms.apply(shared.text, shared.atoms, if #raw_atoms > 0 then raw_draft else text_out, raw_atoms)
			end
		end
		if plan.cloud then
			warm.stop()
			local chat_id = store.new_id()
			req.project = plan.project
			req.device = plan.device
			req.branch = plan.branch
			req.session = chat_id
			req.fresh = true
			req.message_id = store.new_id()
			req.worktree = plan.worktree
			T.sent_here(req.message_id :: string)
			own_notice:set(nil)
			store.creating(req)
			store.open(chat_id)
			slide_to = chat_id
			route.open_session(chat_id)
			-- On the size picked (Work in's Machine), the account's default
			-- until another is; the next new chat starts on the default again.
			local size = CloudMachine.size_for(cloud.machines(), machine_size:peek(), cloud.machine())
			machine_size:set(CloudMachine.size_for(cloud.machines(), nil, cloud.machine()))
			sessions
				.create({ id = chat_id, project = plan.project, branch = plan.branch, cloud = true, machine = size, reach = reach:peek() })
				:after(function(made: any)
					local cwd = if type(made) == "table" then made.cwd else nil
					req.cwd = if type(cwd) == "string" and cwd ~= "" then cwd else nil
					reach:set(nil)
					store.created(chat_id)
					store.send(req):after(function() end, function(_e: any) end)
				end, function(e: any)
					local why = if type(e) == "table" and type(e.message) == "string" and string.find(e.message, " ", 1, true)
						then e.message
						else nil
					store.create_failed(chat_id)
					if route.current:peek().name == "session" and route.current:peek().session == chat_id then
						route.new_chat(plan.project)
						ui.after(0, function()
							failed(why)
						end)
					end
				end)
			return
		end
		own_notice:set { key = "chat.composer.starting", spinner = true }
		req.project = plan.project
		req.device = plan.device
		req.branch = plan.branch
		local warmed = warm.take()
		sessions
			.create({
				id = warmed,
				project = plan.project,
				device = if plan.project then nil else plan.device,
				branch = plan.branch,
				cwd = if plan.worktree then nil else plan.cwd,
				cloud = plan.cloud,
			})
			:after(function(made: any)
				local id = if plan.cloud and type(made) == "table" then made.id else made
				if type(id) ~= "string" then
					if warmed then
						store.unwarm(warmed)
					end
					failed()
					return
				end
				if plan.cloud then
					plan.cwd = if type(made.cwd) == "string" and made.cwd ~= "" then made.cwd else nil
				end
				req.session = id
				req.fresh = true
				req.message_id = store.new_id()
				T.sent_here(req.message_id :: string)
				req.cwd = plan.cwd
				req.worktree = plan.worktree
				own_notice:set(nil)
				store.open(id)
				slide_to = id
				route.open_session(id)
				store.send(req):after(function() end, function(_e: any) end)
			end, function(e: any)
				if warmed then
					store.unwarm(warmed)
				end
				local why = if plan.cloud and type(e) == "table" and type(e.message) == "string" and string.find(e.message, " ", 1, true)
					then e.message
					else nil
				failed(why)
			end)
	end

	local live_branch = ui.state("chat_live_branch", { key = "", name = nil :: string? })
	ui.effect(function()
		local s = open()
		if not s or not s.cwd then
			return
		end
		local key = `{s.id}|{s.cwd}|{if s.running then "run" else "idle"}`
		if live_branch:peek().key == key then
			return
		end
		local cwd, id = s.cwd, s.id
		local known = if live_branch:peek().key:sub(1, #id + 1) == `{id}|` then live_branch:peek().name else nil
		live_branch:set { key = key, name = known or (s :: any).branch }
		local here = sessions.now:peek().here
		local ok, answer = pcall(store.refs, cwd, if s.device ~= here then s.device else nil)
		if not ok or answer == nil then
			return
		end
		answer:after(function(list: any)
			if live_branch:peek().key ~= key then
				return
			end
			for _, ref in list or {} do
				if ref.current then
					live_branch:set { key = key, name = ref.name }
					break
				end
			end
		end, function() end)
	end)
	local accounts = shared.model_accounts(run_device)
	-- (The chip's chosen size: the one its machine is on, or will come back on.)
	ui.effect(function()
		local s = machine.session()
		local size = if s then cloud.resizing:get()[s.chat] or s.machine else nil
		if fixed_size:peek() ~= size then
			fixed_size:set(size)
		end
	end)
	local branch_fixed_state = ui.computed(function(): ds.ComposerFixed?
		local s = open()
		if not s then
			return nil
		end
		local path: string?, project: string? = nil, nil
		if s.project then
			for _, p in sessions.projects:get() do
				if p.id == s.project then
					path, project = p.path, p.name
					break
				end
			end
		end
		local lb = live_branch:get()
		local name = if lb.key:sub(1, #s.id + 1) == `{s.id}|` then lb.name else (s :: any).branch
		local dev = (s :: any).device
		local on: string? = nil
		if dev then
			for _, d in sessions.devices:get() do
				if d.id == dev then
					on = d.name
					break
				end
			end
		end
		local on_cloud = cloud.on_device(dev)
		local machine = if on_cloud then cloud.session_for(s.id, dev) else nil
		local restarting = false
		local size: { string }? = nil
		if on_cloud then
			local to = cloud.resizing:get()[s.id]
			on = "Cloud"
			size = CloudMachine.size_words(CloudMachine.size_name(cloud.machines(), to or (machine and machine.machine)))
			restarting = to ~= nil
		end
		local look = if project and s.project then route.look(s.project) else nil
		return {
			device = on,
			size = size,
			cloud = on_cloud,
			restarting = restarting,
			name = name,
			reach = if machine then machine.reach else nil,
			worktree = path ~= nil and s.cwd ~= nil and s.cwd ~= path,
			project = project,
			hue = if project and s.project then (if look then look.hue else route.hue(s.project)) else nil,
			src = if look then look.src else nil,
			emoji = if look then look.emoji else nil,
		}
	end)
	local function branch_fixed(): ds.ComposerFixed?
		return branch_fixed_state:get()
	end

	local dictation = Dictation.bind(shared.text, function(): string
		return `{session_id:get() or ""}|{if editing:get() then editing:get().item else ""}|{route.current:get().name}`
	end, function(): boolean
		return asks.question:get() ~= nil or asks.approval:get() ~= nil or route.current:get().name == "settings" or route.own_page(route.current:get().name)
	end, "main")

	local composer_sizes = ui.state("chat_composer_sizes", nil :: ds.ComposerSizes?)
	-- The command tray over the composer: how tall it stands, and the room
	-- the page has for it (known once the page is, below).
	local tray_h = ui.state("chat_composer_command_tray", 0)
	local room_for_tray: () -> number? = function(): number?
		return nil
	end
	local room_for_menus: () -> { over: number, under: number }? = function()
		return nil
	end
	local function composer(): Node
		return ds.Composer {
			menu_room = function()
				return room_for_menus()
			end,
			tray_room = function(): number?
				return room_for_tray()
			end,
			on_tray = function(h: number)
				if math.abs(tray_h:peek() - h) >= 0.5 then
					tray_h:set(h)
				end
			end,
			dictation = dictation,
			on_sizes = function(sizes: ds.ComposerSizes)
				composer_sizes:set(sizes)
				if sizes.context == snap:peek() and sizes.ready and not sizes.settling then
					place_snap:set(false)
				end
				if math.abs(shared.dock_h:peek() - sizes.presented) > 0.01 then
					shared.dock_h:set(sizes.presented)
				end
				if math.abs(shared.dock_target:peek() - sizes.target) > 0.01 then
					shared.dock_target:set(sizes.target)
				end
			end,
			keep = "chat",
			toolbar_id = "composer-toolbar",
			open_model = shared.open_model,
			model_open = model_open,
			tray = TRAY,
			aside = function(): number?
				return shared.pill_width_of("jump", shared.at_foot:get()):get()
			end,
			on_pill_width = shared.pill_teller("waiting", "window"),
			value = shared.text,
			atoms = shared.atoms,
			placeholder = ui.t("chat.composer.placeholder"),
			expanded = shown_new,
			snap = snap,
			-- How much wider (narrower, below zero) it lands than it is, as the
			-- sidebar or the panel glides beside the page: its width is the
			-- page's less its room each side (dock.SIDES), up to its own.
			landing = function(): number
				local ahead = motion.landing()
				if math.abs(ahead) < 0.5 then
					return 0
				end
				local most = prefs.conversation_width:get()
				local room = page_w:get() - 2 * 32
				return math.min(most, room + ahead) - math.min(most, room)
			end,
			menus_below = shown_new,
			running = running,
			access = access,
			access_auto = function(): boolean
				return store.offers_auto(model:get())
			end,
			plan = plan,
			model = model,
			effort = effort,
			fast = fast,
			options = options,
			harnesses = function(): { ds.Harness }
				return store.catalog:get().harnesses
			end,
			models_loading = function(): boolean
				return store.catalog:get().complete ~= true
			end,
			model_label = function(): string?
				local s = open()
				if s and s.model == model:get() then
					return s.model_label
				end
				return nil
			end,
			default_model = function(): string?
				local s = open()
				if not s or s.model ~= nil or s.harness == nil then
					return nil
				end
				local m = default_of(store.catalog:get().models, s.harness)
				return m and m.value
			end,
			models = function(): { ds.Model }
				return store.catalog:get().models
			end,
			accounts = accounts.accounts,
			account_group = accounts.account_group,
			on_account = accounts.on_account,
			on_accounts_open = accounts.on_accounts_open,
			on_models_open = function()
				store.refresh_catalog()
			end,
			on_models_retry = function(harness: string)
				store.retry_catalog(harness)
			end,
			on_models_sign_in = accounts.on_sign_in,
			usage = function(): ds.ComposerUsage?
				local s = open()
				if not s or (s.context_tokens == nil and s.context_window == nil) then
					return nil
				end
				return { tokens = s.context_tokens, window = s.context_window }
			end,
			over_art = function(): boolean
				return shown_new() and art.showing:get()
			end,
			project = project,
			projects = where.projects,
			on_new_project = function()
				local add: any = require("@app/screens/shell/boundary").load("@app/screens/shell/add_project")
				if add then
					add.open()
				end
			end,
			device = device,
			devices = where.devices,
			checkout = checkout,
			machine = machine_size,
			machines = machine_choices,
			branch = branch,
			branches = where.branches,
			branches_empty = where.branches_empty,
			branch_fixed = branch_fixed,
			fixed_machine = {
				value = fixed_size,
				items = function(): { any }
					return CloudMachine.chat_size_choices(cloud.machines(), cloud.machine(), running:get()) :: any
				end,
				on_choose = function(size: string)
					local s = machine.session()
					if s and s.machine ~= size then
						machine.pick(size)
					end
				end,
				note = function(): string?
					return CloudMachine.size_note(machine.session(), running:get())
				end,
			},
			on_reach = function(r: string)
				local s = open()
				local machine = if s then cloud.session_for(s.id, (s :: any).device) else nil
				if machine then
					cloud.set_session_reach(machine.chat, r)
				end
			end,
			reach = reach,
			reach_default = cloud.reach,
			cargo = shared.cargo,
			on_remove_cargo = shared.remove_cargo,
			cargo_chip = Carried.chip_spec,
			on_attach = function()
				ui.open_files({ title = ui.t("chat.composer.attach_files"):get(), multiple = true }):after(function(files: any)
					if files and #files > 0 then
						shared.attach_files(files)
					end
				end, function() end)
			end,
			on_files = function(files: { any })
				shared.dropping:set({})
				shared.drop_files(files)
			end,
			on_paste_image = function(): boolean
				store.paste_image():after(function(path: string?)
					if type(path) == "string" and path ~= "" then
						shared.attach_pasted_image(path)
					end
				end, function() end)
				return true
			end,
			drop_overlay = false,
			on_send = send,
			on_stop = function()
				local id = session_id:peek()
				if id then
					store.interrupt(id)
				end
			end,
			send_with = function(): string
				return prefs.send_with:get()
			end,
			on_escape = store.escape,
			queue = shown_queue,
			held = card_held,
			on_held_action = resume_card,
			can_steer = function(): boolean
				local s = open()
				return running:get() and s ~= nil and s.steers == true
			end,
			turn_running = function(): boolean
				return running:get()
			end,
			on_queue_send = function(row: string)
				local held, chat = Held.id_of(row), session_id:peek()
				if CloudMachine.outbox_id(row) then
					return
				elseif not held then
					asks.on_queue_send(row)
				elseif chat and not machine.hold_reason() then
					release(chat, held)
				end
			end,
			on_queue_edit = function(row: string)
				local held, chat = Held.id_of(row), session_id:peek()
				if CloudMachine.outbox_id(row) then
					return
				elseif not held then
					edits.on_queue_edit(row)
					return
				end
				local e = if chat then Held.remove(chat, held) else nil
				if e then
					local words, draft = e.req.text or e.text, shared.text:peek()
					shared.text:set(if draft == "" then words else `{draft}\n\n{words}`)
				end
			end,
			on_queue_save = edits.on_queue_save,
			on_queue_cancel = edits.on_queue_cancel,
			on_queue_remove = function(row: string)
				local held, chat = Held.id_of(row), session_id:peek()
				if held then
					if chat then
						Held.remove(chat, held)
					end
					return
				end
				local sent = CloudMachine.outbox_id(row)
				if sent then
					if chat and can_remove_held() then
						local message = nil
						for _, w in outbox:peek() or {} do
							if w.id == sent then
								message = w.message
								break
							end
						end
						store.remove_held(chat, sent, message):after(function() end, function()
							own_notice:set { tone = "danger", key = "chat.composer.didnt_remove", dismissable = true }
						end)
					end
					return
				end
				asks.on_queue_remove(row)
			end,
			on_queue_reorder = function(from: number, to: number)
				local own = #queue:peek()
				if from <= own and to <= own then
					asks.on_queue_reorder(from, to)
				end
			end,
			todos = asks.todos,
			tasks = tasks,
			on_open_task = function(ref: string)
				local id = session_id:peek()
				if id then
					lanes.open_task(id, ref)
				end
			end,
			on_answer_task = function(ref: string, answer: string)
				local id = session_id:peek()
				if id then
					lanes.answer_task(id, ref, answer, function()
						own_notice:set { tone = "danger", key = "chat.delegates.failed", dismissable = true }
					end)
				end
			end,
			on_stop_task = function(task: string)
				local id = session_id:peek()
				if not id then
					return
				end
				local child = lanes.child_of(task)
				if child then
					sessions.stop(child):after(function() end, function()
						own_notice:set { tone = "danger", key = "chat.delegates.stop_failed", dismissable = true }
					end)
					return
				end
				store.stop_task(id, task):after(function() end, function()
					own_notice:set { tone = "danger", key = "chat.composer.couldnt_stop_task", dismissable = true }
				end)
			end,
			question = asks.question,
			chosen = asks.chosen,
			on_pick = asks.on_pick,
			on_answer = asks.on_answer,
			on_close_question = asks.on_close_question,
			on_back = asks.on_back,
			approval = asks.approval,
			can_always = asks.can_always,
			on_approve = asks.on_approve,
			on_deny = asks.on_deny,
			notice = notice,
			on_dismiss_notice = function()
				own_notice:set(nil)
			end,
			on_notice_action = machine.wake,
			alerts = machine.alerts,
			on_alert_action = machine.on_alert,
			on_dismiss_alert = machine.dismiss,
			disabled = function(): boolean
				local s = store.session:get()
				local id = session_id:get()
				return id ~= nil and s ~= nil and s.id == id and (s.state == "missing" or s.state == "offline")
			end,
			focus = shared.focus,
			mentions = completions.lists,
			on_mention = completions.on_mention,
			mention_enabled = completions.enabled,
			mention_empty = completions.empty,
			mention_sections = completions.sections,
			draft_key = function(): any
				return session_id:get() or ""
			end,
			mention_failed = completions.failed,
			mention_searching = completions.searching,
		}
	end

	local page = ui.ref()
	local page_h = ui.state("chat_page_h", 0)
	local composer_zone = shared.drop_zone("composer")
	local counted = false
	ui.on_mount(function()
		if not counted then
			counted = true
			shared.composer_mounted()
		end
	end)
	ui.on_cleanup(function()
		if counted then
			counted = false
			shared.composer_gone()
		end
	end)
	local rest_tall = ui.computed(function(): number?
		local sizes = composer_sizes:get()
		return if sizes then sizes.rest else nil
	end)
	local function presented_height(): number
		local sizes = composer_sizes:get()
		return if sizes then sizes.presented else shared.dock_h:get()
	end
	room_for_tray = function(): number?
		local h = page.height or 0
		if h <= 0 then
			h = page_h:peek()
		end
		if h <= 0 then
			return nil
		end
		return h - presented_height() - FOOT - TRAY_MARGIN
	end
	-- Where its foot stands in the page, for its footer's menus.
	room_for_menus = function(): { over: number, under: number }?
		local h = page.height or 0
		if h <= 0 then
			h = page_h:get()
		end
		if h <= 0 then
			return nil
		end
		local foot = h - FOOT
		if new_chat() then
			local tall = presented_height()
			local rest = rest_tall:get() or tall
			foot = h / 2 + Placement.new_offset(h, rest, tall, FOOT, Dock.hero_offset()) + tall
		end
		return { over = foot, under = h - foot }
	end
	-- Where it stands: mid-page on a new chat (centred under the title bar),
	-- else docked at the foot (0), as laid out now.
	local function target_y(): number
		if not new_chat() then
			return 0
		end
		local h = page.height or 0
		if h <= 0 then
			h = page_h:get()
		end
		local tall = presented_height()
		if tall <= 0 then
			tall = shared.dock_h:get()
		end
		local rest = rest_tall:get() or tall
		return Placement.dock_offset(h, rest, tall, FOOT, Dock.hero_offset())
	end
	-- Moving between a new chat and a session: its own send from a new chat
	-- slides it down with the prompt (`slide_to`); any other move (another
	-- chat opened, a new chat) puts it there at once, in its new form and
	-- size, no fade, no slide, nothing growing (and as that size is
	-- measured, it follows at once too). In the page, as it grows or the window resizes, it
	-- moves there as the dock's spring did. Motion reduced, it's there.
	local GLIDE = motion.step("slow", "enter")
	-- Snap until this context has valid metrics and its destination has
	-- been laid out. A deferred acknowledgement replaces elapsed deadlines.
	local place = ui.state("chat_composer_place", 0)
	local was_new: boolean? = nil
	local hold = ui.state("chat_composer_hold", 0)
	local held_tall: number? = nil
	local gliding, holding: any = nil, nil
	local glide_goal: number? = nil
	local function cancel_glide()
		if gliding then gliding:cancel(); gliding = nil end
		glide_goal = nil
	end
	local function cancel_hold()
		if holding then holding:cancel(); holding = nil end
	end
	local function glide_to(y: number)
		local immediate = motion.reduced() or place_snap:get()
		if not immediate and gliding and glide_goal == y then return end
		cancel_glide()
		if immediate or math.abs(place:peek() - y) < 0.5 then
			place:set(y)
			return
		end
		glide_goal = y
		gliding = anime.animate(place, { value = y, duration = GLIDE.duration, ease = GLIDE.ease })
	end
	ui.on_cleanup(function()
		cancel_glide()
		cancel_hold()
	end)
	ui.effect(function()
		local y = target_y()
		local nc = new_chat()
		local switched = was_new ~= nil and nc ~= was_new
		was_new = nc
		local sent = switched and not nc and slide_to ~= nil
		if switched and nc then
			slide_to = nil
		end
		if switched and not sent then
			ui.batch(function()
				place_snap:set(true)
				form_new:set(nc)
				snap:set(snap:peek() + 1)
			end)
		elseif sent then
			ui.batch(function()
				place_snap:set(false)
				form_new:set(nc)
			end)
		else
			form_new:set(nc)
		end
		if nc then
			cancel_glide()
			place:set(y)
			local tall = presented_height()
			if model_open:get() then
				cancel_hold()
				held_tall = held_tall or tall
				hold:set(held_tall - tall)
			elseif held_tall then
				held_tall = nil
				cancel_hold()
				if motion.reduced() then hold:set(0)
				else holding = anime.animate(hold, { value = 0, duration = GLIDE.duration, ease = GLIDE.ease }) end
			end
			return
		end
		cancel_hold()
		held_tall = nil
		hold:set(0)
		glide_to(y)
	end)
	-- On a new chat the command tray opens up from the pill, which stays
	-- where it is; only what doesn't fit over it moves the composer down.
	local tray_shift = ui.state("chat_composer_tray_shift", 0)
	local shifting: any = nil
	ui.effect(function()
		local want = 0
		if new_chat() then
			local h = page.height or 0
			local tall = presented_height()
			local rest = rest_tall:get() or tall
			local at = Placement.new_offset(h, rest, tall, FOOT, Dock.hero_offset())
			local above = h / 2 + at - TRAY_MARGIN
			local below = h / 2 - FOOT - tall - at
			want = math.clamp(tray_h:get() - above, 0, math.max(0, below))
		end
		if shifting then
			shifting:cancel()
			shifting = nil
		end
		if motion.reduced() or math.abs(tray_shift:peek() - want) < 0.5 then
			tray_shift:set(want)
		else
			shifting = anime.animate(tray_shift, { value = want, duration = GLIDE.duration, ease = GLIDE.ease })
		end
	end)
	ui.on_cleanup(function()
		if shifting then
			shifting:cancel()
		end
	end)
	-- Split focus can change the draft without changing page mode. Every
	-- such context owns its snap; only an intentional new-chat send glides.
	local chat_was: string? = route.chat:peek().session
	ui.effect(function()
		local now = route.chat:get().session
		if now ~= chat_was then
			chat_was = now
			if slide_to ~= nil and now == slide_to then
				place_snap:set(false)
				return
			end
			slide_to = nil
			ui.batch(function()
				place_snap:set(true)
				snap:set(snap:peek() + 1)
			end)
		end
	end)
	return ui.overlay {
		ref = page,
		opacity = function(): number
			return if route.own_page(route.current:get().name) then 0 else 1
		end,
		on_resize = function(size: { w: number, h: number })
			if size.h >= 1 and math.abs(page_h:peek() - size.h) >= 1 then
				page_h:set(size.h)
			end
			if math.abs(page_w:peek() - size.w) >= 0.5 then
				page_w:set(size.w)
			end
		end,
		absolute = true,
		left = 0,
		right = 0,
		top = 0,
		bottom = 0,
		pointer_events = "none",
		ui.row {
			absolute = true,
			pointer_events = "none",
			left = 0,
			right = 0,
			top = function(): any
				return if new_chat() then "50%" else nil
			end,
			bottom = function(): any
				return if new_chat() then nil else FOOT
			end,
			px = require("@app/screens/chat/dock").SIDES,
			justify = "center",
			id = "chat-composer-dock",
			y = function(): number
				if not new_chat() then
					return place:get()
				end
				local tall = presented_height()
				if tall <= 0 then
					tall = shared.dock_h:get()
				end
				local rest = rest_tall:get() or tall
				local at = Placement.new_offset(page.height or 0, rest, tall, FOOT, Dock.hero_offset())
				return at + hold:get() + tray_shift:get()
			end,
			ui.div {
				id = "chat-composer",
				hook = "chat.composer",
				provide = { session = session_id },
				w_full = true,
				pointer_events = "auto",
				max_w = motion.spring(
					ui.computed(function(): number
						return prefs.conversation_width:get()
					end),
					DOCK
				),

				on_file_hover = composer_zone.on_file_hover,
				on_file_drop = composer_zone.on_file_drop,
				drop_when = composer_zone.drop_when,
				on_drag_over = composer_zone.on_drag_over,
				on_drag_leave = composer_zone.on_drag_leave,
				on_hover = composer_zone.on_hover,
				on_drop = composer_zone.on_drop,
				ui.show(function(): boolean
					return not route.needs_project:get() and not route.own_page(route.current:get().name)
				end, composer()),
			},
		},
		DropOverlay { shown = shared.carrying, id = "chat-drop" },
		DropOverlay { shown = shared.carrying_session, id = "chat-drop-mention", label = ui.t("chat.composer.drop_to_mention") :: any },
	}
end

return Composer
