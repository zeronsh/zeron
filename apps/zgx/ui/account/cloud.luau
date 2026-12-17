local auth = require("@account/auth")
local locale = require("@ds/locale")
local toast = require("@ds/toast")

local M = {}

export type Status = {
	state: string,
	available: boolean,
	device: string?,
	credits: number?,
	error: string?,
	failed_action: string?,
	awake: number?,
	max_awake: number?,
	machines: { Machine }?,
	machine: string?,
	reach: string?,
}
export type Machine = { id: string, name: string?, vcpu: number, memory_gb: number, disk_gb: number, rate: number }
export type Disk = { used: number, capacity: number, level: string }
export type Session = {
	chat: string,
	device: string,
	state: string,
	space: string?,
	repo: string?,
	error: string?,
	failed_action: string?,
	machine: string?,
	reach: string?,
	stage: string?,
	disk: Disk?,
	wake_blocked: { reason: string?, needed: number? }?,
	expires: number?,
	restored: number?,
}
export type Repo = {
	name: string,
	private: boolean,
	branch: string?,
	clone_url: string?,
	pushed: number,
	account: string?,
	accounts: { string }?,
	installation: number?,
}
export type Now = {
	phase: string,
	status: Status?,
	repos: { Repo }?,
	repos_loading: boolean,
	repos_failure: string?,
	failure: string?,
	machine_failure: string?,
	reach_failure: string?,
}

M.now = ui.state("account_cloud", { phase = "unknown", repos_loading = false } :: Now)
do
	local was = M.now:peek()
	if was.phase == "loading" or was.repos_loading then
		local next = table.clone(was) :: any
		next.phase = if was.status then "ready" else "unknown"
		next.repos_loading = false
		M.now:set(next)
	end
end

local function patch(fields: { [string]: any })
	local next = table.clone(M.now:peek()) :: any
	for k, v in fields do
		next[k] = v
	end
	M.now:set(next)
end

M.sessions = ui.state("account_cloud_sessions", {} :: { Session })
-- A size change under way, by chat: the size its machine restarts on, until
-- it's up on it (or the change failed).
M.resizing = ui.state("account_cloud_resizing", {} :: { [string]: string })
M.wakes = ui.state("account_cloud_wakes", {} :: { [string]: { busy: boolean?, failure: string? } })
do
	local was = M.wakes:peek()
	if next(was) ~= nil then
		local next_wakes = {}
		for chat, w in was do
			if w.failure then
				next_wakes[chat] = { failure = w.failure }
			end
		end
		M.wakes:set(next_wakes)
	end
end

function M.is_on(s: Status?): boolean
	return s ~= nil and s.available and s.device ~= nil and s.state ~= "off" and s.state ~= "deleting"
end

function M.offered(): boolean
	local s = M.now:get().status
	return auth.state:get() == "signed_in" and s ~= nil and s.available
end

function M.on(): boolean
	return M.offered() and M.is_on(M.now:get().status)
end

function M.reaches(name: string?): Repo?
	if not name or not M.on() then
		return nil
	end
	local wanted = string.lower(name)
	for _, r in M.now:get().repos or {} do
		if string.lower(r.name) == wanted then
			return r
		end
	end
	return nil
end

function M.take(s: Status)
	local was_on = M.is_on(M.now:peek().status)
	patch { phase = "ready", status = s, failure = nil :: any }
	if M.is_on(s) then
		if not was_on or M.now:peek().repos == nil then
			M.load_repos()
		end
	elseif M.now:peek().repos ~= nil then
		patch { repos = nil :: any }
	end
end

function M.load()
	if M.now:peek().phase == "unknown" or M.now:peek().phase == "failed" then
		patch { phase = "loading" }
	end
	ui.call("cloud.status", nil):after(function(s: any)
		M.take(s)
	end, function(e: any)
		if M.now:peek().status then
			patch { failure = e.message }
		else
			patch { phase = "failed", failure = e.message }
		end
	end)
end

function M.load_repos(done: (() -> ())?)
	patch { repos_loading = true }
	ui.call("cloud.repos", nil):after(function(list: any)
		patch { repos = list or {}, repos_loading = false, repos_failure = nil :: any }
		if done then
			done()
		end
	end, function(e: any)
		local word = if type(e) == "table" and type(e.message) == "string" then e.message else "failed"
		if word == "github_not_connected" then
			patch { repos = {}, repos_loading = false, repos_failure = word }
		else
			patch { repos_loading = false, repos_failure = word }
		end
		if done then
			done()
		end
	end)
end

function M.ask_sessions(): any
	return ui.call("cloud.sessions", nil)
end
function M.ask_wake(args: { [string]: any }): any
	return ui.call("cloud.wake", args)
end
function M.ask_sleep(args: { [string]: any }): any
	return ui.call("cloud.sleep", args)
end
function M.ask_retry(args: { [string]: any }): any
	return ui.call("cloud.retry", args)
end
function M.ask_set_machine(machine: string): any
	return ui.call("cloud.set_machine", { machine = machine })
end
function M.ask_set_reach(reach: string): any
	return ui.call("cloud.set_reach", { reach = reach })
end
function M.ask_set_session_reach(chat: string, reach: string): any
	return ui.call("cloud.set_session_reach", { chat = chat, reach = reach })
end

function M.reach(): string?
	local s = M.now:get().status
	return s and s.reach
end

function M.machines(): { Machine }
	local s = M.now:get().status
	return (s and s.machines) or {}
end

function M.machine(): string?
	local s = M.now:get().status
	return s and s.machine
end

function M.on_device(device: string?): boolean
	return device ~= nil and string.sub(device, 1, 6) == "cloud-"
end

function M.session_for(chat: string?, device: string?): Session?
	local list = M.sessions:get()
	if chat then
		for _, s in list do
			if s.chat == chat then
				return s
			end
		end
	end
	if device then
		for _, s in list do
			if s.device == device then
				return s
			end
		end
	end
	return nil
end

local function same(a: any, b: any): boolean
	if type(a) ~= "table" or type(b) ~= "table" then
		return a == b
	end
	for k, v in a do
		if not same(v, b[k]) then
			return false
		end
	end
	for k in b do
		if a[k] == nil then
			return false
		end
	end
	return true
end

local READ_GAP_MS = 1500
local reading = false
local read_at = -READ_GAP_MS

local SETTLING = { provisioning = true, starting = true, stopping = true, deleting = true }
local SETTLING_EVERY, RESTING_EVERY = 3000, 60000
local function holds(s: Session): boolean
	return SETTLING[s.state] == true or s.stage == "updating" or s.stage == "slow"
end

local WATCH = 60
local held_at = -math.huge
local sends_seen: { [string]: boolean } = {}
local WATCH_TICK = ui.state("account_cloud_watch", 0)

local function note_holding(list: { Session })
	for _, s in list do
		if holds(s) then
			held_at = os.time()
			return
		end
	end
end

local function settle_resizing(list: { Session })
	local resizing = M.resizing:peek()
	if next(resizing) == nil then
		return
	end
	for _, s in list do
		local to = resizing[s.chat]
		if to and ((s.state == "ready" and s.machine == to) or s.state == "error" or s.state == "data_expired") then
			M.resizing:set_key(s.chat, nil :: any)
		end
	end
end

function M.load_sessions(force: boolean?)
	if reading or (not force and ui.now() - read_at < READ_GAP_MS) then
		return
	end
	reading, read_at = true, ui.now()
	M.ask_sessions():after(function(list: any)
		reading = false
		local next_list = list or {}
		note_holding(next_list)
		settle_resizing(next_list)
		if not same(M.sessions:peek(), next_list) then
			M.sessions:set(next_list)
		end
	end, function()
		reading = false
	end)
end

local function take_session(s: Session)
	settle_resizing({ s })
	note_holding({ s })
	local list = table.clone(M.sessions:peek())
	for i, was in list do
		if was.chat == s.chat then
			list[i] = s
			M.sessions:set(list)
			return
		end
	end
	table.insert(list, s)
	M.sessions:set(list)
end

function M.sending(id: string)
	if sends_seen[id] then
		return
	end
	sends_seen[id] = true
	held_at = math.max(held_at, os.time())
	ui.after(0, function()
		WATCH_TICK:set(WATCH_TICK:peek() + 1)
	end)
end

function M.follow(on: () -> boolean)
	local settling = ui.computed(function(): boolean
		for _, s in M.sessions:get() do
			if holds(s) then
				return true
			end
		end
		return false
	end)
	ui.effect(function()
		if not on() then
			return
		end
		if M.now:peek().status == nil then
			M.load()
		end
		M.load_sessions()
		WATCH_TICK:get()
		local close = settling:get()
		local left = held_at + WATCH - os.time()
		if not close and left >= 0 then
			close = true
			ui.after(left * 1000 + 100, function()
				WATCH_TICK:set(WATCH_TICK:peek() + 1)
			end)
		end
		ui.every(if close then SETTLING_EVERY else RESTING_EVERY, function()
			M.load_sessions()
		end)
	end)
end

function M.wake_state(chat: string?): { busy: boolean?, failure: string? }
	return (chat and M.wakes:get()[chat]) or {}
end

local function set_wake(chat: string, w: { busy: boolean?, failure: string? }?)
	M.wakes:set_key(chat, w :: any)
end

function M.clear_failure(chat: string)
	if M.wakes:peek()[chat] then
		set_wake(chat, nil)
	end
end

local function word_of(e: any): string
	return if type(e) == "table" and type(e.message) == "string" then e.message else "failed"
end

local function act(chat: string, ask: () -> any)
	set_wake(chat, { busy = true })
	ask():after(function(s: any)
		set_wake(chat, nil)
		if s then
			take_session(s)
		end
		M.load_sessions(true)
	end, function(e: any)
		set_wake(chat, { failure = word_of(e) })
		-- A wake that failed ends a restart on a new size: none is under way.
		if M.resizing:peek()[chat] then
			M.resizing:set_key(chat, nil :: any)
		end
		M.load_sessions(true)
	end)
end

local function is_busy(chat: string): boolean
	local w = M.wakes:peek()[chat]
	return w ~= nil and w.busy == true
end

function M.wake(chat: string, machine: string?)
	if not is_busy(chat) then
		act(chat, function(): any
			return M.ask_wake({ chat = chat, machine = machine })
		end)
	end
end

function M.fresh(chat: string, machine: string?)
	if not is_busy(chat) then
		act(chat, function(): any
			return M.ask_retry({ chat = chat, machine = machine })
		end)
	end
end

function M.resize(chat: string, machine: string)
	if is_busy(chat) then
		return
	end
	set_wake(chat, { busy = true })
	M.resizing:set_key(chat, machine :: any)
	M.ask_sleep({ chat = chat }):after(function()
		set_wake(chat, nil)
		M.wake(chat, machine)
	end, function(e: any)
		M.resizing:set_key(chat, nil :: any)
		set_wake(chat, { failure = word_of(e) })
	end)
end

function M.set_machine(id: string)
	local status = M.now:peek().status
	if not status or status.machine == id then
		return
	end
	local was = status.machine
	local shown = table.clone(status) :: any
	shown.machine = id
	patch { status = shown, machine_failure = nil :: any }
	M.ask_set_machine(id):after(function(s: any)
		if s then
			M.take(s)
		end
	end, function(e: any)
		local back = table.clone(M.now:peek().status or status) :: any
		back.machine = was
		patch { status = back, machine_failure = word_of(e) }
	end)
end

function M.set_reach(reach: string)
	local status = M.now:peek().status
	if not status or status.reach == nil or status.reach == reach then
		return
	end
	local was = status.reach
	local shown = table.clone(status) :: any
	shown.reach = reach
	patch { status = shown, reach_failure = nil :: any }
	M.ask_set_reach(reach):after(function(s: any)
		if s then
			M.take(s)
		end
	end, function(e: any)
		local back = table.clone(M.now:peek().status or status) :: any
		back.reach = was
		patch { status = back, reach_failure = word_of(e) }
	end)
end

function M.set_session_reach(chat: string, reach: string)
	local s = M.session_for(chat, nil)
	if not s or s.reach == reach then
		return
	end
	local was = s.reach
	local shown = table.clone(s) :: any
	shown.reach = reach
	take_session(shown)
	M.ask_set_session_reach(chat, reach):after(function(answer: any)
		if answer then
			take_session(answer)
		end
	end, function(e: any)
		local now = M.session_for(chat, nil)
		if now then
			local back = table.clone(now) :: any
			back.reach = was
			take_session(back)
		end
		toast.show {
			title = locale.s("account.cloud.reach_not_changed"),
			body = if word_of(e) ~= "failed" then word_of(e) else nil,
			tone = "danger",
		}
		M.load_sessions(true)
	end)
end

function M.usage(from: string, to: string): any
	return ui.call("cloud.usage", { from = from, to = to })
end

function M.branches(repo: string, default: string?): any
	return ui.call("cloud.branches", { repo = repo, default = default })
end

function M.device(): string?
	local s = M.now:get().status
	return if M.on() and s then s.device else nil
end

function M.forget()
	M.now:set { phase = "unknown", repos_loading = false }
	M.sessions:set({})
	M.wakes:set({})
end

return M
