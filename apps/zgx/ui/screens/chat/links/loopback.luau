-- A link to localhost, opened for the chat it was written in (plan §7b,
-- routing 3): `localhost:3000` in a reply means port 3000 of the machine its
-- chat runs on, not of this one. So it is never handed to a browser as it is
-- written:
--
--   the owner serves that port (`previews.services(owner)`)   its address
--       through the preview proxy (`http://<device>.<project>.localhost:<proxy>`
--       with the link's path, query and fragment): right on any machine
--   it doesn't, and its chat runs on this Mac                 the link, as it
--       is written
--   it doesn't, and its chat runs on another machine           a toast, "localhost:3000
--       is on <device>" and Copy link; nothing is opened (this Mac's own
--       localhost is not what was meant)
--
-- A link already to a preview address (`web.proj.localhost:7400`, one of the
-- owner's services' own) is left as it is.
--
-- The host watches one chat's previews at a time, so one that isn't being
-- watched is, from the click, for up to `WAIT_MS` (previews.use, then given
-- back): a host that doesn't answer in time says what no answer says, that
-- the owner serves nothing.
--
-- `install()` sets this as ds/links' `gate`: every road a web link takes goes
-- through it (Links.take: a click, ⌘, ⌥, a middle click; the menus' entries),
-- the link opening by `Links.deliver` once decided.
--
--   Loopback.serving(owner, port, done)   `done(list)`: the services of the
--       owner, as the host has them (nil: it didn't answer)
--   Loopback.decide(owner, url, list)     { kind = "preview", url, name } |
--       { kind = "preview_link" } (already a preview address) |
--       { kind = "here" } | { kind = "elsewhere", device }
--   Loopback.where(url, owner, done)      ds/links' `Where` of a link
--   Loopback.tip(url, owner)              what a localhost link's tooltip adds
--       ("→ preview web", "on Build box"), or nil, from what is known now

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

-- Where a chat runs: whether it is this Mac, and the device (its id, its
-- name) when it isn't. A chat the list doesn't have (not heard of yet) is
-- taken to be this Mac's.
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

-- The services of `owner` when the host has them for it: at once, or once it
-- has been asked and has answered (≤ WAIT_MS), the watch given back as it is
-- known. `done(nil)`: no answer in time.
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

-- A URL's authority, lower-cased: `web.proj.localhost:7400`.
local function authority(url: string): string?
	local a = string.match(url, "^%a[%w+.%-]*://([^/?#]*)")
	return if a then string.lower(a) else nil
end

-- What a service is called: its name, else its process, else its host.
local function called(sv: any): string
	if type(sv.name) == "string" and sv.name ~= "" then
		return sv.name
	elseif type(sv.process) == "string" and sv.process ~= "" then
		return sv.process
	end
	return authority(tostring(sv.url or "")) or tostring(sv.port)
end

-- The service of the owner that serves `port`, as the owner's machine has
-- it (`mine`: that device's name, when it is known): not one of another
-- device's (a port two machines share is two services), the owner's own
-- preferred.
local function service_on(list: { any }, port: number, mine: string?): any?
	local found: any = nil
	for _, sv in list do
		if tonumber(sv.port) == port and type(sv.url) == "string" and sv.url ~= "" then
			local device = if type(sv.device) == "string" and sv.device ~= "" then sv.device else nil
			local other = device ~= nil and mine ~= nil and device ~= mine
			if not other and (found == nil or (device ~= nil and device == mine)) then
				found = sv
			end
		end
	end
	return found
end

-- The name of this Mac, as the services say it (the devices' own).
local function mac_name(): string?
	local now: any = sessions.now:peek()
	local devices: { any } = if type(now) == "table" and type(now.devices) == "table" then now.devices else {}
	for _, d in devices do
		if d.here then
			return d.name
		end
	end
	return nil
end

-- What to do with `url` (a link to localhost) of `owner`, given the owner's
-- services (nil: not known).
function M.decide(owner: string, url: string, list: { any }?): any
	local port = Links.loopback(url) :: number
	local at = authority(url)
	for _, sv in list or {} do
		if type(sv.url) == "string" and authority(sv.url) == at then
			return { kind = "preview_link" }
		end
	end
	local where = M.where_is(owner)
	local sv = service_on(list or {}, port, if where.here then mac_name() else where.name)
	if sv then
		-- (The service's address, with the link's own path, query and fragment.)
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

-- The toast for a link to a port of another machine: not opened.
local function elsewhere(url: string, device: string?)
	local port = Links.loopback(url) :: number
	ds.toast.show {
		title = ui.t("chat.links.localhost_elsewhere", { port = port, device = device or ui.t("chat.links.another_device"):get() }),
		tone = "warning",
		action = if Links.can_copy then { label = ui.t("ds.links.copy_link"), run = "chat_links.copy_link", value = url } else nil,
	}
end

-- A click on a link to localhost (`mods`: the keys held).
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

-- What a link's port is for its owner (ds/links `Where`), for its menu.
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

-- A tooltip's word on a link to localhost, from what the host has told
-- already (a hover asks nothing of it): where it goes for its owner.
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
