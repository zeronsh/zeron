local Draft = require("@ds/draft_text")
local compaction = require("@ds/compaction")
local sessions = require("@account/sessions")

local M = {}

M.MIN_TOKENS = 200000
M.ID = "idle-compact"

local DISMISSED = ui.persist("idle_compact_dismissed", {} :: { [string]: string })
local TICK = ui.state("idle_compact_tick", 0)
local due: { [number]: boolean } = {}

local function now_ms(): number
	return os.time() * 1000
end

local function judge_again_at(ms: number)
	local key = math.ceil(ms / 1000)
	if due[key] then
		return
	end
	due[key] = true
	ui.after(math.max(0, ms - now_ms()) + 250, function()
		due[key] = nil
		TICK:set(TICK:peek() + 1)
	end)
end

function M.expiry_key(s: any): string
	return tostring(s.cache_expires or "unknown")
end

function M.shows(s: any, now: number, draft: string, put_away: string?): boolean
	if not s or s.state ~= "ready" then
		return false
	end
	if s.harness ~= "claude-code" or s.child == true or s.running == true then
		return false
	end
	if (s.context_tokens or 0) < M.MIN_TOKENS then
		return false
	end
	if s.cache_expires ~= nil and s.cache_expires > now then
		return false
	end
	if string.sub(draft, 1, 1) == "/" then
		return false
	end
	return put_away ~= M.expiry_key(s)
end

M.setting = ui.state("idle_compact_setting", nil :: boolean?)

function M.load_setting()
	local ok, p = pcall(ui.call, "settings.engine", { method = "GetIdleCompactSettings", params = {} })
	if not ok or not p then
		return
	end
	p:after(function(v: any)
		if type(v) == "table" and v.compactIdleChats ~= nil then
			M.setting:set(v.compactIdleChats == true)
		end
	end, function() end)
end

function M.compacts(row: any): boolean
	if row.compact_idle ~= nil then
		return row.compact_idle == true
	end
	return M.setting:peek() ~= false
end

function M.toggle(row: any): any
	local next = not M.compacts(row)
	local follows = next == (M.setting:peek() ~= false)
	return sessions.compact_idle(row.id, if follows then nil else next)
end

export type Bind = {
	session: () -> any,
	text: any,
	send: (id: string) -> (),
}

function M.bind(c: Bind): any
	local b = {}
	b.alert = ui.computed(function(): any
		TICK:get()
		local s = c.session()
		if not s then
			return nil
		end
		local now = now_ms()
		if s.cache_expires ~= nil and s.cache_expires > now then
			judge_again_at(s.cache_expires)
		end
		if not M.shows(s, now, Draft.sub(c.text, 1, 1), DISMISSED:get()[s.id]) then
			return nil
		end
		return {
			id = M.ID,
			tone = "info",
			title = ui.t("chat.composer.idle_compact.title", { n = compaction.short(s.context_tokens) }):get(),
			action = ui.t("chat.composer.idle_compact.action"):get(),
			dismissable = true,
		}
	end)
	function b.merged(others: State<{ any }>?): State<{ any }>
		return ui.computed(function(): { any }
			local mine = b.alert:get()
			local rest = if others then others:get() else {}
			if not mine then
				return rest
			end
			local out = { mine }
			for _, x in rest do
				table.insert(out, x)
			end
			return out
		end)
	end
	function b.on_alert(other: ((id: string) -> ())?): (id: string) -> ()
		return function(id: string)
			if id ~= M.ID then
				if other then
					other(id)
				end
				return
			end
			local s = c.session()
			if s then
				c.send(s.id)
			end
		end
	end
	function b.on_dismiss(other: ((id: string) -> ())?): (id: string) -> ()
		return function(id: string)
			if id ~= M.ID then
				if other then
					other(id)
				end
				return
			end
			local s = c.session()
			if s then
				DISMISSED:set_key(s.id, M.expiry_key(s))
			end
		end
	end
	return b
end

return M
