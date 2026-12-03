-- What's said of a chat's Cloud machine, and what can be done about it: pure functions over a session and the sizes on offer, nothing drawn.

local M = {}

local function say(key: string, english: string, args: { [string]: any }?): string
	if (ui :: any) == nil then
		return english
	end
	return ui.t(`chat.cloud_machine.{key}`, args):get()
end

export type Notice = { text: string, tone: string?, spinner: boolean?, action: string?, quiet: boolean?, boot: boolean? }

M.LONG_WAIT = 3600

function M.holds_gb(n: number): number
	return math.floor(n)
end
function M.needs_gb(n: number): number
	return math.ceil(n)
end

function M.rate(multiplier: number?): string
	local m = multiplier or 1
	local text = string.format("%.2f", m)
	text = string.gsub(text, "0+$", "")
	text = string.gsub(text, "%.$", "")
	return `{text}×`
end

local function whole(n: number): string
	local text = string.format("%.1f", n)
	text = string.gsub(text, "%.0$", "")
	return text
end

function M.cells(m: any): (string, string, string)
	return say("cell_vcpu", `{whole(m.vcpu)} vCPU`, { n = whole(m.vcpu) }),
		say("cell_memory", `{whole(m.memory_gb)} GB memory`, { n = whole(m.memory_gb) }),
		say("cell_disk", `{M.holds_gb(m.disk_gb)} GB disk`, { n = tostring(M.holds_gb(m.disk_gb)) })
end

function M.specs(m: any): string
	return say("specs", `{whole(m.vcpu)} vCPU · {whole(m.memory_gb)} GB memory · {M.holds_gb(m.disk_gb)} GB disk`, {
		vcpu = whole(m.vcpu),
		memory = whole(m.memory_gb),
		disk = tostring(M.holds_gb(m.disk_gb)),
	})
end

function M.machine_name(m: any): string
	return m.name or m.id
end

local function stage_words(stage: string?): string?
	if not stage then
		return nil
	end
	if stage == "start" or stage == "wake" or stage == "clone" or stage == "branch" then
		if stage == "clone" then
			return say("stage_clone", "cloning the repository")
		elseif stage == "branch" then
			return say("stage_branch", "checking out the branch")
		end
		return say("stage_start", "starting up")
	end
	return if string.find(stage, " ", 1, true) then stage else nil
end

function M.line(s: any, opts: { intent: boolean?, restarting: string? }?): Notice?
	local intent = opts ~= nil and opts.intent == true
	local state = s.state
	-- A size the person picked, its machine restarting on it: said as what it
	-- is (progress, in the info tone: the chip's glyph says it too).
	local restarting = if opts then opts.restarting else nil
	if restarting and state ~= "error" and state ~= "data_expired" then
		return { text = say("restarting", `Restarting on {restarting}…`, { size = restarting }), spinner = true }
	end
	if state == "data_expired" or state == "error" or (s.wake_blocked and s.wake_blocked.reason == "disk_too_small") then
		return nil
	end
	if s.stage == "updating" and (state == "ready" or state == "starting" or state == "provisioning") then
		return { text = say("updating", "Updating its Cloud machine…"), spinner = true, boot = true }
	elseif s.stage == "slow" and (state == "ready" or state == "starting" or state == "provisioning") then
		return { text = say("slow", "Waking its Cloud machine is taking longer than usual…"), spinner = true, boot = true }
	elseif state == "sleeping" then
		return { text = say("asleep", "Cloud machine asleep — it wakes when you send"), action = say("wake", "Wake"), quiet = not intent }
	elseif state == "provisioning" or state == "starting" then
		local stage = stage_words(s.stage)
		if stage then
			return { text = say("waking_stage", `Waking its Cloud machine — {stage}…`, { stage = stage }), spinner = true, boot = true }
		end
		return {
			text = if state == "provisioning"
				then say("provisioning", "Starting a Cloud machine…")
				else say("waking", "Waking its Cloud machine…"),
			spinner = true,
			boot = true,
		}
	elseif state == "stopping" then
		return { text = say("stopping", "Its Cloud machine is going to sleep…"), spinner = true }
	elseif state == "deleting" then
		return { text = say("deleting", "Deleting its Cloud machine…"), spinner = true }
	end
	return nil
end

function M.sending_last(list: any): boolean
	local n = list:len()
	local last = if n > 0 then list:at(n) else nil
	return last ~= nil and last.role == "user" and last.waiting == "sending"
end

function M.hold_reason(s: any?): string?
	if not s then
		return nil
	end
	if s.state == "data_expired" then
		return "fresh"
	end
	if s.wake_blocked and s.wake_blocked.reason == "disk_too_small" then
		return "size"
	end
	return nil
end

function M.held_label(reason: string?): string
	if not reason then
		return say("held_sending", "Sending…")
	end
	return if reason == "fresh" then say("held_fresh_short", "Waits for a fresh machine") else say("held_size_short", "Waits for a size")
end

M.OUTBOX = "outbox:"

function M.outbox_rows(list: { any }?, removable: boolean): { any }
	local out = {}
	for _, w in list or {} do
		if w.held and w.id then
			table.insert(out, {
				id = M.OUTBOX .. w.id,
				text = w.text or "",
				waiting = if w.failure then say("outbox_failed", "Didn't send") else say("outbox_uploading", "Uploading…"),
				removable = removable,
			})
		end
	end
	return out
end

function M.outbox_id(row: string): string?
	if string.sub(row, 1, #M.OUTBOX) == M.OUTBOX then
		return string.sub(row, #M.OUTBOX + 1)
	end
	return nil
end

function M.has_outbox(list: { any }?): boolean
	for _, w in list or {} do
		if w.held then
			return true
		end
	end
	return false
end

function M.held_words(reason: string, count: number): string
	if reason == "fresh" then
		return say("held_fresh", "Your message will send once a fresh machine starts", { n = count })
	end
	return say("held_size", "Your message will send once you pick a size", { n = count })
end

function M.send_failure_words(failure: string): string
	if string.find(failure, "too many files are waiting", 1, true) then
		return say("store_full", "Too many files are waiting for Cloud machines to collect them. Try again once one has.")
	end
	local first = string.upper(string.sub(failure, 1, 1)) .. string.sub(failure, 2)
	return if string.match(first, "[%.!?]$") then first else first .. "."
end

function M.waiting_of(list: { any }?, now: number): ({ { at: number } }, { failure: string, message: string? }?)
	local out, failed = {}, nil
	for _, w in list or {} do
		if w.failure then
			failed = failed or { failure = w.failure, message = w.message }
		elseif w.sent and not (w.expires and w.expires <= now) then
			table.insert(out, { at = w.sent })
		end
	end
	return out, failed
end

function M.age_words(secs: number): string
	if secs < 3600 then
		local n = math.max(1, secs // 60)
		return say("ago_minutes", if n == 1 then "1 minute ago" else `{n} minutes ago`, { n = n })
	elseif secs < 86400 then
		local n = secs // 3600
		return say("ago_hours", if n == 1 then "1 hour ago" else `{n} hours ago`, { n = n })
	end
	local n = secs // 86400
	return say("ago_days", if n == 1 then "1 day ago" else `{n} days ago`, { n = n })
end

local DAY = 86400
local EXPIRY_SOON, EXPIRY_VERY_SOON = 7 * DAY, DAY
M.RESTORED_FOR = 7 * DAY

function M.restored_level(s: any, now: number): string?
	if not s.restored or now - s.restored > M.RESTORED_FOR then
		return nil
	end
	return string.format("%d", s.restored)
end

local RANK = { ok = 0, warn = 1, critical = 2, soon = 1, very_soon = 2 }

function M.rank(level: string?): number
	return RANK[level or "ok"] or 0
end

function M.expiry_level(s: any, now: number): string?
	if s.state ~= "sleeping" or not s.expires then
		return nil
	end
	local left = s.expires - now
	if left <= EXPIRY_VERY_SOON then
		return "very_soon"
	end
	return if left <= EXPIRY_SOON then "soon" else nil
end

local function days_left(s: any, now: number): number
	return math.max(1, math.floor((s.expires - now) / DAY + 0.5))
end

function M.percent_full(disk: any): number
	if not disk.capacity or disk.capacity <= 0 then
		return 0
	end
	return math.clamp(math.floor(disk.used / disk.capacity * 100), 0, 100)
end

export type Alert = {
	kind: string,
	level: string?,
	tone: string,
	title: string,
	summary: string,
	body: string,
	picks: boolean?,
	action: string?,
	action_label: string?,
	dismissable: boolean?,
}

function M.failure_words(word: string): string
	if word == "disk_too_small" then
		return say("too_small", "That size can't hold this chat's files. Pick a bigger one.")
	elseif word == "offline" then
		return say("offline", "You're offline. Try again once you're back.")
	elseif word == "outdated" then
		return say("outdated", "This version of Zeron can't wake Cloud machines. Update it in About.")
	elseif string.find(word, " ", 1, true) then
		return word
	end
	return say("wake_failed_body", "The machine didn't wake. Try again in a moment.")
end

export type Waiting = { count: number, age: number }
function M.alert(s: any, opts: { now: number, failure: string?, dismissed: ((kind: string, level: string) -> boolean)?, send_failed: { failure: string }?, queued_old: Waiting? }): Alert?
	local function put_away(kind: string, level: string): boolean
		return opts.dismissed ~= nil and opts.dismissed(kind, level)
	end
	if s.state == "data_expired" then
		return {
			kind = "data_expired",
			tone = "warning",
			title = say("expired_title", "Machine's files are gone"),
			summary = say("expired_summary", "The conversation is kept"),
			body = if s.repo
				then say("expired_body_on", `This chat's machine slept too long and its files were deleted. The conversation is kept. A fresh machine starts over from {s.repo}, on the same branch; what was pushed comes back with it.`, { repo = s.repo })
				else say("expired_body", "This chat's machine slept too long and its files were deleted. The conversation is kept. A fresh machine starts over from its repository, on the same branch; what was pushed comes back with it."),
			action = "fresh",
			action_label = say("fresh", "Start a fresh machine"),
		}
	end
	local blocked = s.wake_blocked
	if blocked and blocked.reason == "disk_too_small" then
		local needed = M.needs_gb(blocked.needed or 0)
		return {
			kind = "wake_blocked",
			tone = "warning",
			title = say("blocked_title", "Machine can't wake"),
			summary = say("blocked_summary", `It needs {needed} GB of disk`, { needed = needed }),
			body = say("blocked_body", `This chat's machine can't wake: it needs {needed} GB of disk. Pick a size that holds it, and it wakes there.`, { needed = needed }),
			picks = true,
		}
	end
	if s.state == "error" then
		local why = s.error or say("failed_unknown", "Something went wrong on its machine.")
		return {
			kind = "failed",
			tone = "danger",
			title = say("failed_title", "Machine failed"),
			summary = why,
			body = why,
			action = "retry",
			action_label = say("retry", "Try again"),
		}
	end
	if opts.failure then
		local why = M.failure_words(opts.failure)
		return {
			kind = "wake_failed",
			tone = "danger",
			title = say("wake_failed_title", "Machine didn't wake"),
			summary = why,
			body = why,
			action = "retry",
			action_label = say("retry", "Try again"),
			dismissable = true,
		}
	end
	if opts.send_failed then
		local why = M.send_failure_words(opts.send_failed.failure)
		return {
			kind = "send_failed",
			tone = "danger",
			title = say("send_failed_title", "A message didn't send"),
			summary = why,
			body = why,
			action = "retry_send",
			action_label = say("retry", "Try again"),
		}
	end
	local queued = opts.queued_old
	local wakes = s.state == "sleeping" or s.state == "stopping" or s.state == "starting" or s.state == "provisioning"
	if queued and queued.count > 0 and wakes then
		local ago = M.age_words(queued.age)
		return {
			kind = "queued_old",
			tone = "info",
			title = say("queued_old_title", if queued.count == 1 then "A queued message sends when it wakes" else `{queued.count} queued messages send when it wakes`, { n = queued.count }),
			summary = say("queued_old_summary", `Queued {ago}`, { ago = ago }),
			body = say("queued_old_body", `Queued {ago}, they send as soon as this chat's machine wakes. Remove any you no longer want from the queue first.`, { ago = ago }),
		}
	end
	local function disk_alert(): Alert?
		local d = s.disk
		if not d or (d.level ~= "warn" and d.level ~= "critical") or put_away("disk", d.level) then
			return nil
		end
		local percent = M.percent_full(d)
		local used, capacity = M.needs_gb(d.used), M.holds_gb(d.capacity)
		return {
			kind = "disk",
			level = d.level,
			tone = if d.level == "critical" then "danger" else "warning",
			title = say("disk_title", `Disk {percent}% full`, { percent = percent }),
			summary = say("disk_summary", `{used} of {capacity} GB on this chat's machine`, { used = used, capacity = capacity }),
			body = if d.level == "critical"
				then say("disk_body_critical", `This chat's machine has used {used} of its {capacity} GB and can fail once it's full. A bigger size gives it room.`, { used = used, capacity = capacity })
				else say("disk_body", `This chat's machine has used {used} of its {capacity} GB. A bigger size gives it room before it runs out.`, { used = used, capacity = capacity }),
			picks = true,
			dismissable = true,
		}
	end
	local disk = disk_alert()
	if disk and disk.level == "critical" then
		return disk
	end
	local expiry = M.expiry_level(s, opts.now)
	if expiry and not put_away("expiring", expiry) then
		local days = days_left(s, opts.now)
		local in_days = if days == 1 then "1 day" else `{days} days`
		return {
			kind = "expiring",
			level = expiry,
			tone = "neutral",
			title = say("expiring_title", "Machine asleep"),
			summary = say("expiring_summary", `Its files are deleted in {in_days}`, { days = days }),
			body = say("expiring_body", `This chat's machine has been asleep a while. Its files are deleted in {in_days} unless it wakes; the conversation is kept either way.`, { days = days }),
			action = "wake",
			action_label = say("wake_now", "Wake it now"),
			dismissable = true,
		}
	end
	if disk then
		return disk
	end
	local restored = M.restored_level(s, opts.now)
	if restored and not put_away("restored", restored) then
		return {
			kind = "restored",
			level = restored,
			tone = "neutral",
			title = say("restored_title", "This chat was restored from its server copy"),
			summary = say("restored_summary", "Its machine rebuilt its copy of the chat"),
			body = say("restored_body", "This chat's machine found its own copy of the conversation damaged and rebuilt it from the server copy."),
			dismissable = true,
		}
	end
	return nil
end

export type Row = {
	id: string,
	name: string,
	specs: string,
	vcpu: string,
	memory: string,
	disk: string,
	rate: string,
	current: boolean,
	disabled: boolean,
	reason: string?,
}
export type Picker = {
	rows: { Row },
	none_fit: boolean,
	body: string?,
	note: string?,
	action: string?,
	action_label: string?,
}

function M.picker(s: any, machines: { any }, a: Alert, opts: { running: boolean? }?): Picker
	local running = opts ~= nil and opts.running == true
	local needed = if a.kind == "wake_blocked" and s.wake_blocked then s.wake_blocked.needed or 0 else 0
	local more_than = if a.kind == "disk" and s.disk then s.disk.capacity else nil
	local rows: { Row } = {}
	local fits = 0
	for _, m in machines do
		local too_small = m.disk_gb < needed or (more_than ~= nil and m.disk_gb <= more_than)
		local current = m.id == s.machine
		local reason: string? = nil
		if current then
			reason = say("current", "Current")
		elseif too_small then
			reason = say("holds", `holds {M.holds_gb(m.disk_gb)} GB`, { gb = M.holds_gb(m.disk_gb) })
		elseif running and s.state == "ready" then
			reason = say("after_turn", "after this turn")
		end
		if not too_small and not current then
			fits += 1
		end
		local vcpu, memory, disk = M.cells(m)
		table.insert(rows, {
			id = m.id,
			name = M.machine_name(m),
			specs = M.specs(m),
			vcpu = vcpu,
			memory = memory,
			disk = disk,
			rate = say("rate", `{M.rate(m.rate)} credits`, { rate = M.rate(m.rate) }),
			current = current,
			disabled = reason ~= nil,
			reason = reason,
		})
	end
	local none_fit = fits == 0
	if none_fit and a.kind == "wake_blocked" then
		local needs = M.needs_gb(s.wake_blocked and s.wake_blocked.needed or 0)
		return {
			rows = rows,
			none_fit = true,
			body = say("blocked_body_none", `This chat's machine can't wake: it needs {needs} GB of disk.`, { needs = needs }),
			note = say("none_fit", `No machine holds the {needs} GB this chat needs. You can carry on in a new chat from what's pushed; this chat and its files stay as they are.`, { needs = needs }),
			action = "new_chat",
			action_label = say("new_chat", "Start a new chat"),
		}
	elseif none_fit then
		return { rows = rows, none_fit = true, note = say("none_bigger", "This is the biggest machine there is. Removing files is the way to free up room.") }
	end
	return {
		rows = rows,
		none_fit = false,
		note = if a.kind == "disk" and s.state == "ready" then say("restart_note", "Picking a size restarts the machine on it, with its files.") else nil,
	}
end

export type DefaultRow = { id: string, name: string, cells: { string }, current: boolean, trail: string? }
function M.default_rows(machines: { any }, chosen: string?): { DefaultRow }
	local out: { DefaultRow } = {}
	for _, m in machines do
		local vcpu, memory, disk = M.cells(m)
		local current = m.id == chosen
		table.insert(out, {
			id = m.id,
			name = M.machine_name(m),
			cells = { vcpu, memory, disk, say("rate", `{M.rate(m.rate)} credits`, { rate = M.rate(m.rate) }) },
			current = current,
			trail = if current then say("current", "Current") else nil,
		})
	end
	return out
end

export type SizeCells = { vcpu: string, memory: string, disk: string, rate: string }
export type SizeChoice = {
	value: string,
	label: string,
	tag: string?,
	bare: boolean,
	icon: string,
	cells: SizeCells,
}
function M.size_choices(machines: { any }, default: string?): { SizeChoice }
	local out: { SizeChoice } = {}
	for _, m in machines do
		table.insert(out, {
			value = m.id,
			label = M.machine_name(m),
			tag = if m.id == default then say("size_default", "Your default") else nil,
			bare = true,
			icon = "cpu",
			cells = {
				vcpu = whole(m.vcpu),
				memory = say("size_gb", `{whole(m.memory_gb)} GB`, { n = whole(m.memory_gb) }),
				disk = say("size_gb", `{M.holds_gb(m.disk_gb)} GB`, { n = tostring(M.holds_gb(m.disk_gb)) }),
				rate = M.rate(m.rate),
			},
		})
	end
	return out
end

function M.chat_size_choices(machines: { any }, default: string?, running: boolean): { SizeChoice }
	local out = M.size_choices(machines, default)
	if running then
		for _, c in out do
			(c :: any).disabled = true
		end
	end
	return out
end
function M.size_note(s: any?, running: boolean): string?
	if not s then
		return nil
	end
	if running then
		return say("size_note_running", "Size can change once this turn ends.")
	elseif s.state == "ready" or s.state == "starting" or s.state == "provisioning" then
		return say("size_note_awake", "Restarts the machine. Files stay; processes stop.")
	elseif s.state == "sleeping" then
		return say("size_note_asleep", "Wakes the machine on it. Files stay.")
	end
	return nil
end

function M.size_for(machines: { any }, picked: string?, default: string?): string?
	local offered = function(id: string?): boolean
		for _, m in machines do
			if id ~= nil and m.id == id then
				return true
			end
		end
		return false
	end
	if offered(picked) then
		return picked
	elseif offered(default) then
		return default
	end
	return nil
end

function M.size_name(machines: { any }, id: string?): string?
	for _, m in machines do
		if id ~= nil and m.id == id then
			return M.machine_name(m)
		end
	end
	return nil
end

function M.size_words(size: string?, restarting: boolean?): { string }
	if size == nil then
		return {}
	end
	if restarting then
		return { size, say("size_restarting", "restarting") }
	end
	return { size }
end

M.GRID = {
	name = 84,
	columns = {
		{ w = 56, min = 430 },
		{ w = 88, min = 530 },
		{ w = 76, min = 270 },
		{ w = 84, min = 350 },
	},
}

M.ALERT_ID = "cloud_machine"
local SIZE_PREFIX = "cloud_machine_size:"

function M.size_of(id: string): string?
	if string.sub(id, 1, #SIZE_PREFIX) == SIZE_PREFIX then
		return string.sub(id, #SIZE_PREFIX + 1)
	end
	return nil
end

function M.way_on(a: Alert, p: Picker?): (string?, string?)
	if p and p.action then
		return p.action, p.action_label
	end
	return a.action, a.action_label
end

function M.deck_alert(a: Alert, p: Picker?, opts: { failure: string?, busy: boolean?, held: number?, reason: string? }?): { [string]: any }
	local o = opts or {}
	local more: { any }? = nil
	if p then
		local pick = if a.kind == "disk" then say("move_here", "Move here") else say("wake_here", "Wake here")
		more = {}
		for _, r in p.rows do
			table.insert(more :: { any }, {
				id = SIZE_PREFIX .. r.id,
				tone = "info",
				title = r.name,
				cells = { r.vcpu, r.memory, r.disk, r.rate },
				trail = r.reason,
				action = if r.disabled or o.busy then nil else pick,
				disabled = r.disabled,
				current = r.current,
			})
		end
	end
	local body = (p and p.body) or a.body
	local _, label = M.way_on(a, p)
	return {
		id = M.ALERT_ID,
		tone = if a.tone == "neutral" then "info" else a.tone,
		title = a.title,
		detail = if (o.held or 0) > 0 and o.reason
			then M.held_words(o.reason, o.held :: number)
			elseif a.summary ~= body then a.summary
			else nil,
		body = body,
		more = more,
		grid = if more then M.GRID else nil,
		note = if p and o.failure then M.failure_words(o.failure) else (p and p.note),
		action = if o.busy then nil else label,
		spinner = o.busy == true,
		dismissable = a.dismissable == true,
	}
end

function M.dismissed(map: { [string]: { [string]: string } }, chat: string, kind: string, level: string): boolean
	local put = map[chat] and map[chat][kind]
	if kind == "restored" then
		return put == level
	end
	return put ~= nil and M.rank(level) <= M.rank(put)
end

function M.dismiss(map: { [string]: { [string]: string } }, chat: string, kind: string, level: string): { [string]: { [string]: string } }
	local next_map = table.clone(map)
	local kinds = table.clone(map[chat] or {})
	kinds[kind] = level
	next_map[chat] = kinds
	return next_map
end

function M.settle(map: { [string]: { [string]: string } }, s: any, now: number): { [string]: { [string]: string } }
	local kinds = map[s.chat]
	if not kinds then
		return map
	end
	local level_now = {
		disk = if s.disk then s.disk.level else nil,
		expiring = M.expiry_level(s, now),
		restored = M.restored_level(s, now),
	}
	local changed = false
	local kept = {}
	for kind, put in kinds do
		local level = level_now[kind]
		if kind == "restored" then
			if level == put then
				kept[kind] = put
			else
				changed = true
			end
		elseif M.rank(level) == 0 then
			changed = true
		elseif M.rank(level) < M.rank(put) then
			changed = true
			kept[kind] = level
		else
			kept[kind] = put
		end
	end
	if not changed then
		return map
	end
	local next_map = table.clone(map)
	next_map[s.chat] = if next(kept) ~= nil then kept else nil
	return next_map
end

return M
