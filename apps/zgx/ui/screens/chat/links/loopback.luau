
local ds = require("@ds")
local Links = require("@ds/links")
local sessions = require("@account/sessions")
local route = require("@app/screens/shell/route")
local Previews = require("@app/screens/panel/previews")

local M = {}

M.WAIT_MS = 500
local STEP_MS = 50

ds.toast.action("chat_links.copy_link", function(text: any)
	Links.copy(tostring(text))
end)

function M.where_is(owner: string): { here: boolean, id: string?, name: string? }
	local now: any = sessions.now:peek()
	if type(now) ~= "table" or now.state ~= "ready" then
		return { here = true }
	end
	local device: string? = nil
	local function look(list: any)
		for _, c in list or {} do
			if device == nil and c.id == owner and type(c.device) == "string" and c.device ~= "" then
				device = c.device
			end
		end
	end
	look(now.chats)
	look(now.archived)
	for _, children in now.children or {} do
		look(children)
	end
	if device == nil or device == now.here then
		return { here = true }
	end
	local name: string? = nil
	for _, d in now.devices or {} do
		if d.id == device and type(d.name) == "string" and d.name ~= "" then
			name = d.name
		end
	end
	return { here = false, id = device, name = name }
end

function M.serving(owner: string, done: (list: { any }?) -> ())
	if Previews.known(owner) then
		done(Previews.services(owner))
		return
	end
	local release = Previews.use(owner)
	local began = ui.now()
	local function step()
		if Previews.known(owner) then
			local list = Previews.services(owner)
			release()
			done(list)
		elseif ui.now() - began >= M.WAIT_MS then
			release()
			done(nil)
		else
			ui.after(STEP_MS, step)
		end
	end
	step()
end

local function authority(url: string): string?
	local a = string.match(url, "^%a[%w+.%-]*://([^/?#]*)")
	return if a then string.lower(a) else nil
end

local function called(sv: any): string
	if type(sv.name) == "string" and sv.name ~= "" then
		return sv.name
	elseif type(sv.process) == "string" and sv.process ~= "" then
		return sv.process
	end
	return authority(tostring(sv.url or "")) or tostring(sv.port)
end

local function preview_address(url: any): boolean
	if type(url) ~= "string" then
		return false
	end
	local at = authority(url)
	local host = if at then string.match(at, "^([^:]*)") else nil
	return host ~= nil and string.sub(host, -10) == ".localhost"
end

local function service_on(list: { any }, port: number): any?
	for _, sv in list do
		if tonumber(sv.port) == port and preview_address(sv.url) then
			return sv
		end
	end
	return nil
end

function M.decide(owner: string, url: string, list: { any }?): any
	local port = Links.loopback(url) :: number
	local at = authority(url)
	for _, sv in list or {} do
		if preview_address(sv.url) and authority(sv.url) == at then
			return { kind = "preview_link" }
		end
	end
	local where = M.where_is(owner)
	local sv = service_on(list or {}, port)
	if sv then
		local rest = string.match(url, "^%a[%w+.%-]*://[^/?#]*(.*)$") or ""
		local base = string.gsub(sv.url :: string, "/+$", "")
		return { kind = "preview", url = base .. rest, name = called(sv) }
	end
	if where.here then
		return { kind = "here" }
	end
	return { kind = "elsewhere", device = where.name }
end

local function owner_of(owner: string?): string?
	return owner or route.session:peek()
end

local function elsewhere(url: string, device: string?)
	local port = tostring(Links.loopback(url) :: number)
	ds.toast.show {
		title = ui.t("chat.links.localhost_elsewhere", { port = port, device = device or ui.t("chat.links.another_device"):get() }),
		tone = "warning",
		action = if Links.can_copy then { label = ui.t("ds.links.copy_link"), run = "chat_links.copy_link", value = url } else nil,
	}
end

function M.open(url: string, owner_in: string?, mods: Links.Mods?)
	local owner = owner_of(owner_in)
	if not owner then
		Links.deliver(url, nil, mods)
		return
	end
	M.serving(owner, function(list: { any }?)
		local d = M.decide(owner, url, list)
		if d.kind == "preview" then
			Links.deliver(d.url, owner, mods)
		elseif d.kind == "elsewhere" then
			elsewhere(url, d.device)
		else
			Links.deliver(url, owner, mods)
		end
	end)
end

function M.where(url: string, owner_in: string?, done: (found: Links.Where?) -> ())
	local owner = owner_of(owner_in)
	if not owner then
		done(nil)
		return
	end
	M.serving(owner, function(list: { any }?)
		local d = M.decide(owner, url, list)
		if d.kind == "preview" then
			done({ preview = d.name })
		elseif d.kind == "elsewhere" then
			done({ elsewhere = d.device or ui.t("chat.links.another_device"):get() })
		else
			done(nil)
		end
	end)
end

function M.tip(url: string, owner_in: string?): string?
	local owner = owner_of(owner_in)
	if not owner then
		return nil
	end
	local d = M.decide(owner, url, if Previews.known(owner) then Previews.services(owner) else nil)
	if d.kind == "preview" then
		return ui.t("chat.links.tip.preview", { name = d.name }):get()
	elseif d.kind == "elsewhere" and Previews.known(owner) then
		return ui.t("chat.links.tip.elsewhere", { device = d.device or ui.t("chat.links.another_device"):get() }):get()
	end
	return nil
end

function M.install()
	Links.gate = { open = M.open, where = M.where }
end

return M
