local host = require("@app/screens/settings/host")
local api = require("@account/api")
local auth = require("@account/auth")

local M = {}

local calls = ui.state("settings_stub_calls", {} :: { string })
local voice = ui.state("settings_stub_voice", { cohere = "absent", supported = true } :: any)
local refuse = ui.state("settings_stub_refuse", false)
local role = ui.state("settings_stub_role", "admin")
local about_next = ui.state("settings_stub_about_next", "ok")
local delete_word = ui.state("settings_stub_delete_word", "ok")
local step_up_word = ui.state("settings_stub_step_up_word", "ok")
local keys_mode = ui.state("settings_stub_keys", "some")
local signing_keys = {
	{ key = "k_dev", fingerprint = "9f3a 21c0 77be 04d1 aa10 bb20 cc30 dd40", device_name = "dev", device_id = "d_dev", this_device = false, created_at = 1793600000 },
	{ key = "k_old", fingerprint = "0b0b 1c1c 2d2d 3e3e 4f4f 5a5a 6b6b 7c7c", device_name = "old-laptop", device_id = "d_old", this_device = false, created_at = 1780000000, revoked_at = 1785000000 },
	{ key = "k_mac", fingerprint = "a1b2 c3d4 e5f6 0718 2930 4a5b 6c7d 8e9f", device_name = "Ada's MacBook Pro", device_id = "d_mac", this_device = true, created_at = 1790000000 },
}
local signing_in: { ok: any, bad: any }? = nil
local function waiting(): any
	local p = {}
	function p.after(_self: any, ok: ((any) -> ())?, bad: ((any) -> ())?)
		signing_in = { ok = ok, bad = bad }
	end
	return p
end
local function signed_in_again(word: string?)
	local w = signing_in
	signing_in = nil
	if not w then
		return
	end
	if word then
		if w.bad then
			w.bad({ message = word })
		end
	elseif w.ok then
		w.ok(true)
	end
end
local photo_word = ui.state("settings_stub_photo_word", "ok")
local last_crop = ui.state("settings_stub_last_crop", {} :: any)
local photo_n = 0

local function log(entry: string)
	calls:push(entry)
end

local function settled(value: any, word: string?): any
	local p = { done = true, value = if word then nil else value, error = if word then { message = word } else nil }
	function p.after(self: any, ok: ((any) -> ())?, bad: ((any) -> ())?)
		if word then
			if bad then
				bad({ message = word })
			end
		elseif ok then
			ok(value)
		end
	end
	return p
end

local function change(value: any): any
	if refuse:peek() then
		refuse:set(false)
		return settled(nil, "refused")
	end
	return settled(value)
end

local me = { first_name = "Ada", last_name = "Lovelace", name = "Ada Lovelace", email = "ada@example.net" }
local card: api.Card = {
	username = "ada",
	first_name = "Ada",
	number = 1815,
	joined_on = "2026-10-31",
	badges = {},
	scene = 0,
	holo = "glyph",
	sky = 0,
}
local members = {
	{ id = "om_ada", user_id = "user_ada", name = "Ada Lovelace", email = "ada@example.net", role = "admin", you = true, username = "ada" },
	{ id = "om_grace", user_id = "user_grace", name = "Grace Hopper", email = "grace@example.net", role = "member", username = "grace" },
	{ id = "om_alan", user_id = "user_alan", name = "Alan Turing", email = "alan@example.net", role = "member", username = "alan" },
}
local invitations = {
	{ id = "inv_1", email = "edsger@example.net", state = "pending", created_at = "2026-10-30T10:00:00Z" },
	{ id = "inv_2", email = "barbara@example.net", state = "expired", created_at = "2026-10-01T10:00:00Z" },
}
local orgs = {
	{ id = "om_ada", organization_id = "org_1", name = "Analytical Engines", role = "admin" },
}
local policies = {
	allowWholeOrgShare = true,
	allowLocalHostDrivers = true,
	allowLocalVaultLeases = false,
	defaultLocalApprovalOwnerOnly = true,
	orgCloudEnabled = false,
	orgCloudMemberMonthlyCreditCap = nil,
}
local pending_invitations: { any } = {}
local engine: { [string]: any } = {
	GetCommitCredit = { enabled = false, cloud = false },
	GetWorktreeSettings = {
		settings = { useCustomDirectory = false },
		defaultDirectory = "~/.zeron/worktrees",
		effectiveDirectory = "~/.zeron/worktrees",
	},
	GetTitleSettings = {},
	GetNativeSubagents = { switchable = { "claude-code" }, off = {} },
	GetCodeMode = { supported = { "codex", "muse" }, enabled = {} },
	GetZeronMcpOnly = { supported = { "claude-code", "codex", "pi" }, on = {} },
	GetBackgroundSettings = { keepRunningAfterQuit = true },
}
local banners = { desktop = true, background_only = true, agent_updates = true }
local error_reporting = { enabled = true, envDisabled = false }

local function find(list: { any }, id: string): number?
	for i, item in list do
		if item.id == id then
			return i
		end
	end
	return nil
end

local answers: { [string]: (arg: any) -> any } = {
	["account.me"] = function()
		return settled(table.clone(me))
	end,
	["dictation.call"] = function(arg: any)
		local v = voice:peek()
		return settled(if arg.op == "status"
			then {
				supported = v.supported,
				models = {
					{ id = "parakeet-ultra-q8", name = "Parakeet Ultra", size = 740363168, memory = 1150000000, installed = true, present = true, marks = { "nvidia", "moondream" }, languages = table.create(25, "") },
					{ id = "cohere-transcribe-q5", name = "Cohere Transcribe", size = 1796963840, memory = 2800000000, installed = v.cohere == "installed", present = v.cohere ~= "absent", slow = true, marks = { "cohere" }, languages = table.create(14, "") },
				},
			}
			elseif arg.op == "inputs" then {}
			else nil)
	end,
	["account.rename"] = function(name: string)
		local r = change(nil)
		if r.error then
			return r
		end
		local first, rest = string.match(name, "^(%S+)%s*(.*)$")
		me.name, me.first_name, me.last_name = name, first or name, rest or ""
		return settled(table.clone(me))
	end,
	["account.set_title"] = function(title: string)
		local r = change(nil)
		if r.error then
			return r
		end
		me.title = if title ~= "" then title else nil
		return settled(table.clone(me))
	end,
	["account.photo_size"] = function()
		return settled({ w = 1200, h = 800 })
	end,
	["account.set_photo"] = function(arg: any)
		local r = change(nil)
		if r.error then
			return r
		end
		if photo_word:peek() ~= "ok" then
			local word = photo_word:peek()
			photo_word:set("ok")
			return settled(nil, word)
		end
		photo_n += 1
		me.avatar = string.format("https://staging.zeron.sh/auth/avatars/%032x", photo_n)
		last_crop:set({ x = arg.x, y = arg.y, side = arg.side })
		return settled(table.clone(me))
	end,
	["account.photo_file"] = function()
		return settled("assets/favicons/zeron.png")
	end,
	["account.remove_photo"] = function()
		me.avatar = nil
		return settled(table.clone(me))
	end,
	["account.delete"] = function(arg: any)
		local word = delete_word:peek()
		if arg.confirm ~= me.email then
			return settled(nil, "invalid")
		elseif word ~= "ok" then
			return settled(nil, word)
		end
		return settled(true)
	end,
	["account.delete_signed_in"] = function(arg: any)
		local word = step_up_word:peek()
		if arg.confirm ~= me.email then
			return settled(nil, "invalid")
		elseif word == "wait" then
			return waiting()
		elseif word ~= "ok" then
			return settled(nil, word)
		end
		return settled(true)
	end,
	["account.signing_keys"] = function()
		if keys_mode:peek() == "none" then
			return settled({ keys = {}, new_keys = {} })
		end
		local out = {}
		for _, k in signing_keys do
			table.insert(out, table.clone(k))
		end
		return settled({ keys = out, new_keys = { "k_dev" } })
	end,
	["account.revoke_key"] = function(key: string)
		for _, k in signing_keys do
			if k.key == key then
				k.revoked_at = 1793700000
			end
		end
		return settled(true)
	end,
	["account.members"] = function()
		local out = {}
		for _, m in members do
			table.insert(out, table.clone(m))
		end
		return settled(out)
	end,
	["account.invitations"] = function()
		if role:peek() ~= "admin" then
			return settled(nil, "refused")
		end
		local out = {}
		for _, i in invitations do
			table.insert(out, table.clone(i))
		end
		return settled(out)
	end,
	["account.remove_member"] = function(arg: any)
		local r = change(nil)
		if not r.error then
			local at = find(members, arg.id)
			if at then
				table.remove(members, at)
			end
		end
		return r
	end,
	["account.set_role"] = function(arg: any)
		local r = change(nil)
		if not r.error then
			local at = find(members, arg.id)
			if at then
				members[at].role = arg.role
			end
		end
		return r
	end,
	["account.revoke_invite"] = function(arg: any)
		local r = change(nil)
		if not r.error then
			local at = find(invitations, arg.id)
			if at then
				table.remove(invitations, at)
			end
		end
		return r
	end,
	["account.resend_invite"] = function()
		return change(nil)
	end,
	["account.rename_org"] = function()
		return change(nil)
	end,
	["settings.engine"] = function(arg: any)
		local m = arg.method
		if string.sub(m, 1, 3) == "Set" then
			local r = change(nil)
			if r.error then
				return r
			end
			local get = "Get" .. string.sub(m, 4)
			if m == "SetZeronMcpOnly" or m == "SetCodeMode" or m == "SetNativeSubagents" then
				log(`settings.engine:{m}:{arg.params.harness}:{arg.params.targetDeviceId or ""}`)
			end
			if m == "SetCommitCredit" then
				engine[get] = { enabled = arg.params.enabled, cloud = false }
			elseif m == "SetWorktreeSettings" then
				local w = table.clone(engine[get])
				w.settings = arg.params
				engine[get] = w
			elseif m == "SetTitleSettings" or m == "SetBackgroundSettings" then
				engine[get] = arg.params
			elseif m == "SetZeronMcpOnly" then
				local cur = engine[get]
				local on = table.clone(cur.on)
				local idx = table.find(on, arg.params.harness)
				if arg.params.enabled and not idx then
					table.insert(on, arg.params.harness)
				elseif not arg.params.enabled and idx then
					table.remove(on, idx)
				end
				engine[get] = { supported = cur.supported, on = on }
			elseif m == "SetCodeMode" then
				local cur = engine[get]
				local enabled = table.clone(cur.enabled)
				local idx = table.find(enabled, arg.params.harness)
				if arg.params.enabled and not idx then
					table.insert(enabled, arg.params.harness)
				elseif not arg.params.enabled and idx then
					table.remove(enabled, idx)
				end
				engine[get] = { supported = cur.supported, enabled = enabled }
			end
			return settled(engine[get])
		end
		return settled(engine[m])
	end,
	["notifications.get"] = function()
		if refuse:peek() then
			refuse:set(false)
			return settled(nil, "failed")
		end
		return settled(table.clone(banners))
	end,
	["notifications.set"] = function(arg: any)
		local r = change(nil)
		if not r.error then
			for k, v in arg do
				banners[k] = v
			end
		end
		return r
	end,
	["errors.get"] = function()
		return settled({
			enabled = error_reporting.enabled and not error_reporting.envDisabled,
			envDisabled = error_reporting.envDisabled,
		})
	end,
	["errors.set"] = function(on: any)
		local r = change(nil)
		if r.error then
			return r
		end
		error_reporting.enabled = on == true
		return settled({
			enabled = error_reporting.enabled and not error_reporting.envDisabled,
			envDisabled = error_reporting.envDisabled,
		})
	end,
	["agents.update"] = function()
		return settled(nil)
	end,
	["agents.set_update_policy"] = function()
		return settled(nil)
	end,
	["about.check"] = function()
		local next = about_next:peek()
		if next == "pending" then
			return { done = false, after = function() end }
		elseif next ~= "ok" then
			return settled(nil, next)
		end
		return settled({ latest = "0.2.140", available = true })
	end,
	["about.apply"] = function()
		local next = about_next:peek()
		if next == "pending" then
			return { done = false, after = function() end }
		elseif next ~= "ok" then
			return settled(nil, next)
		end
		return settled({ version = "0.2.140" })
	end,
	["fonts.list"] = function()
		return settled({
			{ family = "Fira Code", mono = true },
			{ family = "Inter", mono = false },
			{ family = "JetBrains Mono", mono = true },
			{ family = "Noto Serif", mono = false },
		})
	end,
	["wallpaper.keep"] = function(arg: any)
		local name = string.match(arg.path, "[^/]+$") or arg.path
		return settled({ path = arg.path, name = name, w = 512, h = 512 })
	end,
}

local function detail(arg: any): string
	if type(arg) == "string" then
		return arg
	elseif type(arg) == "table" then
		return arg.id or arg.method or arg.name or arg.path or ""
	end
	return ""
end

local stub = host :: any
stub.call = function(name: string, arg: any?): any
	log(if detail(arg) ~= "" then `{name}:{detail(arg)}` else name)
	local answer = answers[name]
	return if answer then answer(arg) else settled(nil)
end
stub.invoke = function(name: string, arg: any?)
	log(if detail(arg) ~= "" then `{name}:{detail(arg)}` else name)
	if name == "account.cancel_step_up" then
		signed_in_again("cancelled")
	end
end
stub.open_files = function(_opts: any): any
	log("open_files")
	return settled({ { path = "assets/favicons/zeron.png", name = "zeron.png", size = 1, type = "image/png" } })
end

local apis = api :: any
apis.username = function(): any
	log("account.username")
	return settled(nil)
end
apis.check = function(name: string): any
	log(`account.check_username:{name}`)
	return settled({ available = true })
end
apis.card = function(name: string): any
	log(`account.card:{name}`)
	return settled(table.clone(card))
end
apis.orgs = function(): any
	log("account.orgs")
	local out = {}
	for _, o in orgs do
		local entry = table.clone(o)
		if entry.organization_id == "org_1" then
			entry.role = role:peek()
		end
		table.insert(out, entry)
	end
	return settled(out)
end
apis.create_org = function(name: string): any
	log(`account.create_org:{name}`)
	local r = change(nil)
	if r.error then
		return r
	end
	local id = `org_{#orgs + 1}`
	table.insert(orgs, { id = `om_{#orgs + 1}`, organization_id = id, name = name, role = "admin" })
	return settled({ organization_id = id })
end
apis.switch_org = function(id: string): any
	log(`account.switch_org:{id}`)
	local r = change(nil)
	if r.error then
		return r
	end
	local cur = table.clone(auth.account:peek() :: any)
	cur.organization_id = id
	auth.account:set(cur)
	return settled({ organization_id = id })
end
apis.leave_org = function(id: string): any
	log(`account.leave_org:{id}`)
	local r = change(true)
	if r.error then
		return r
	end
	for i, o in orgs do
		if o.organization_id == id then
			table.remove(orgs, i)
			break
		end
	end
	return r
end
apis.delete_org = function(id: string, confirm: string): any
	log(`account.delete_org:{id}`)
	local word = delete_word:peek()
	if confirm ~= "Analytical Engines" then
		return settled(nil, "invalid")
	elseif word ~= "ok" then
		return settled(nil, word)
	end
	return settled(true)
end
apis.delete_org_signed_in = function(id: string, confirm: string): any
	log(`account.delete_org_signed_in:{id}`)
	local word = step_up_word:peek()
	if confirm ~= "Analytical Engines" then
		return settled(nil, "invalid")
	elseif word == "wait" then
		return waiting()
	elseif word ~= "ok" then
		return settled(nil, word)
	end
	return settled(true)
end
apis.pending_invitations = function(): any
	log("account.pending_invitations")
	local out = {}
	for _, i in pending_invitations do
		table.insert(out, table.clone(i))
	end
	return settled(out)
end
apis.accept_invitation = function(id: string): any
	log(`account.accept_invitation:{id}`)
	local r = change(nil)
	if r.error then
		return r
	end
	for idx, inv in pending_invitations do
		if inv.id == id then
			table.insert(orgs, { id = `om_{#orgs + 1}`, organization_id = inv.organization_id, name = inv.organization_name or inv.organization_id, role = inv.role or "member" })
			table.remove(pending_invitations, idx)
			return settled({ ok = true, organization_id = inv.organization_id, role = inv.role or "member" })
		end
	end
	return settled({ ok = true, organization_id = "org_2", role = "member" })
end
apis.decline_invitation = function(id: string): any
	log(`account.decline_invitation:{id}`)
	local r = change(true)
	if r.error then
		return r
	end
	for idx, inv in pending_invitations do
		if inv.id == id then
			table.remove(pending_invitations, idx)
			break
		end
	end
	return r
end
apis.org_policies = function(id: string): any
	log(`account.org_policies:{id}`)
	return settled(table.clone(policies))
end
apis.update_org_policies = function(id: string, patch: { [string]: any }): any
	log(`account.update_org_policies:{id}`)
	local r = change(nil)
	if r.error then
		return r
	end
	for k, v in patch do
		(policies :: any)[k] = v
	end
	return settled(table.clone(policies))
end
apis.invite = function(_org: string, emails: { string }): any
	log(`account.invite:{#emails}`)
	if refuse:peek() then
		refuse:set(false)
		return settled(nil, "refused")
	end
	local sent, failed = {}, {}
	for _, e in emails do
		if string.find(e, "taken", 1, true) then
			table.insert(failed, { email = e, error = "exists" })
		else
			table.insert(sent, e)
			table.insert(invitations, 1, { id = `inv_{e}`, email = e, state = "pending", created_at = "2026-10-31T10:00:00Z" })
		end
	end
	return settled({ sent = sent, failed = failed })
end
local agents = require("@account/agents")
local function agents_of(target: string?): any
	if target == "cloud" then
		local function one(id: string, name: string, mark: string, group: any, accounts: { any }): any
			group.accounts = accounts
			return {
				id = id,
				name = name,
				mark = mark,
				installed = true,
				can_install = false,
				can_add = true,
				enabled = #accounts > 0,
				version = nil,
				installing = false,
				login = "idle",
				accounts = accounts,
				groups = { group },
			}
		end
		local codex = { { id = "c1", email = "ada@example.com", plan = "Pro", session = 0.1, week = 0.2, active = true } }
		return {
			state = "ready",
			target = target,
			list = {
				one("claude-code", "Claude Code", "claude", { id = "anthropic", name = "Anthropic", login = "Claude Code", key = "Anthropic" }, {}),
				one("codex", "Codex", "openai", { id = "openai", name = "OpenAI", login = "Codex", key = "OpenAI" }, codex),
				one("muse", "Muse Code", "muse", { id = "meta", name = "Meta", login = "Muse Code", key = "Meta" }, {}),
			},
		}
	end
	local name = if target then "Codex" else "Claude Code"
	local id = if target then "codex" else "claude-code"
	return {
		state = "ready",
		target = target,
		list = {
			{
				id = id,
				name = name,
				mark = if target then "openai" else "claude",
				installed = true,
				can_install = true,
				enabled = true,
				version = "1.0.0",
				installing = false,
				login = "idle",
				accounts = {},
			},
		},
	}
end
local agent_stub = agents :: any
agent_stub.load = function()
	log("agents.load")
	agents.now:set(agents_of(agents.now:peek().target))
end
agent_stub.target = function(device: string?)
	log(`agents.target:{device or ""}`)
	agents.now:set(agents_of(device))
end
local function set_login(id: string, login: string, account: any?)
	local now = table.clone(agents.now:peek())
	local list = {}
	for _, a in now.list do
		local one = table.clone(a)
		if one.id == id then
			one.login = login
			if account then
				one.accounts = { account }
			end
		end
		table.insert(list, one)
	end
	now.list = list
	agents.now:set(now)
end
agent_stub.add_key = function(id: string, provider: string, _key: string, name: string?): any
	log(if name then `agents.add_key:{id}:{provider}:{name}` else `agents.add_key:{id}:{provider}`)
	local p = {}
	function p.after(_self: any, ok: ((any) -> ())?, _bad: ((any) -> ())?)
		if ok then
			ok(nil)
		end
	end
	return p
end
agent_stub.sign_in_to = function(id: string, provider: string)
	log(`agents.sign_in_to:{id}:{provider}`)
end
agent_stub.sign_in = function(id: string)
	log(`agents.sign_in:{id}`)
	set_login(id, "code")
end
agent_stub.cancel = function(id: string)
	log(`agents.cancel:{id}`)
	set_login(id, "idle")
end
agent_stub.complete = function(id: string, code: string)
	log(`agents.complete:{id}:{code}`)
	set_login(id, "idle", { id = "acc_1", email = "ada@example.net", plan = "Max", session = 0.2, week = 0.4, active = true })
end

local sessions_stub = require("@account/sessions") :: any
sessions_stub.rename_device = function(id: string, name: string): any
	log(`sessions.rename_device:{id}:{name}`)
	return change(nil)
end

local auths = auth :: any
auths.sign_out = function(done: (() -> ())?)
	log("account.sign_out")
	auth.account:set({ state = "signed_out", env = "staging" } :: any)
	if done then
		done()
	end
end

ui.command {
	id = "settings_stub.restoring",
	title = "The engine hasn't answered yet",
	run = function()
		auth.account:set({ state = "restoring", env = "staging" } :: any)
	end,
}
ui.command {
	id = "settings_stub.signed_out",
	title = "The engine says signed out",
	run = function()
		auth.account:set({ state = "signed_out", env = "staging" } :: any)
	end,
}

ui.command {
	id = "settings_stub.member_joins",
	title = "A member joins",
	run = function()
		table.insert(members, { id = "om_edsger", name = "Edsger Dijkstra", email = "edsger@example.net", role = "member" })
		local at = find(invitations, "inv_1")
		if at then
			table.remove(invitations, at)
		end
		local store = require("@app/screens/settings/store")
		store.load_members()
		store.load_invitations()
	end,
}
ui.command {
	id = "settings_stub.signed_in_again",
	title = "Signed in again in the browser",
	run = function()
		signed_in_again(nil)
	end,
}
ui.command {
	id = "settings_stub.sign_in",
	title = "Signed in",
	run = function()
		auth.account:set({
			state = "signed_in",
			env = "staging",
			user = { id = "user_ada", email = "ada@example.net", first_name = "Ada" },
			organization_id = "org_1",
		} :: any)
	end,
}
ui.command {
	id = "settings_stub.open_account",
	title = "Open Settings' old Account page",
	run = function()
		require("@app/screens/shell/route").settings("account")
	end,
}
local window_theme = ui.state("settings_stub_window_theme", {} :: { [string]: any })
ui.command {
	id = "settings_stub.read_theme",
	title = "Read the window's theme",
	run = function()
		local t = require("@ds/look").window_theme() or {}
		window_theme:set({
			accent = t.accent,
			keyword = t["zeron.syntax.keyword"],
			body = t["font.size.md"],
			window = t["zeron.window"],
			sans = t["font.sans"],
			mono = t["font.mono"],
			secondary = t["text.secondary"],
			tertiary = t["text.tertiary"],
			page_bg = t["zeron.inset.bg"],
			page_edge = t["zeron.inset.edge"],
			working_dot = t["zeron.status.dot.working"],
			working = t["zeron.status.working"],
			find = t["zeron.editor.match"],
			file_token = t["zeron.composer.token.file"],
			marker = t["zeron.prose.marker"],
			link = require("@ds/look").accented_ink(nil)(),
			accented_ink = ui.theme.get("zeron.accented.ink"),
			accent_ink = ui.theme.get("accent"),
		})
	end,
}
ui.command {
	id = "settings_stub.refuse_next",
	title = "Refuse the next change",
	run = function()
		refuse:set(true)
	end,
}
ui.command {
	id = "settings_stub.error_reporting_env_disabled",
	title = "Error reporting disabled by env",
	run = function()
		error_reporting.envDisabled = true
	end,
}
ui.command {
	id = "settings_stub.add_pending_invite",
	title = "Add a pending org invitation",
	run = function()
		table.insert(pending_invitations, {
			id = "pinv_2",
			organization_id = "org_invited",
			organization_name = "Babbage Foundry",
			email = "ada@example.net",
			role = "member",
			state = "pending",
		})
	end,
}
ui.command {
	id = "settings_stub.not_admin",
	title = "Not an admin",
	run = function()
		role:set("member")
	end,
}

require("./cloud_stub")
require("./registry_stub")
require("./multiplayer_stub")

return M
