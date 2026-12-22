--!nonstrict
-- Frozen previews of live browser pages (lane 19 runtime).
--
-- A preview is taken only when the person asks (Capture preview), from the
-- page that is live for that layer, through lane 20's DOM bridge
-- (tab/dom_session "screenshot": the page drawn again from its DOM, every
-- field empty, editable text left out). Before it, a probe refuses while a
-- password, payment or one-time-code field has text in it. The picture
-- must be a PNG of the same page (origin, scope) within the size cap.
--
-- Previews live in a bounded memory cache (Model.PREVIEW_CACHE_N pictures,
-- Model.PREVIEW_CACHE_BYTES) and are gone at restart, unless the layer's
-- person turned "Keep preview in file" on: then `keep` saves the picture into
-- the Design (service browser_lab, one undoable change; the service refuses
-- for a layer without the opt-in). A preview never loads the page again.
local Model = require("../engine/browser_model")
local Live = require("./browser_live")

local M = {}

local cache = Model.preview_cache()
-- deps (tests): { dom = module|false, service, after, now, decode = false }
local deps: any = {}
local signal: any = nil
local rev = 0

function M._set_deps(d: any?)
	deps = d or {}
	cache = Model.preview_cache()
	signal = if deps.signal ~= nil then deps.signal else nil
end

local function ui_(): any
	local ok, m = pcall(function()
		return require("./pointer").ui
	end)
	return if ok then m else nil
end

local function sig(): any
	if signal == nil then
		local u = ui_()
		signal = if u and u.state then u.state("design-lab.browser.previews", 0) else false
	end
	return signal or nil
end

local function bump()
	rev += 1
	local s = sig()
	if s then
		s:set(rev)
	end
end

local function follow()
	local s = sig()
	if s then
		local _ = s:get()
	end
end

local function dom(): any?
	if deps.dom ~= nil then
		return deps.dom or nil
	end
	local ok, m = pcall(function()
		return require("./dom_session")
	end)
	return if ok and type(m) == "table" and type(m.new) == "function" then m else nil
end

local function service(): any
	if deps.service then
		return deps.service
	end
	return require("../zeron")("design-lab").service()
end

-- Whether previews can be taken in this build (lane 20's bridge present).
function M.available(): boolean
	return dom() ~= nil
end

-- The preview kept in memory for session/layer `key` (reactive), or nil.
function M.get(key: string?): any
	follow()
	return if key then cache.by[key] else nil
end

-- Memory previews of Design `did`'s board layers, most recent first.
function M.list(did: string): { any }
	follow()
	local out = {}
	for _, k in cache.order do
		local p = cache.by[k]
		if p and p.did == did and p.node_id then
			table.insert(out, p)
		end
	end
	return out
end

function M.forget(key: string)
	Model.preview_drop(cache, key)
	bump()
end

-- Drops every memory preview of `did` (clearing browser data).
function M.clear(did: string?)
	for _, k in table.clone(cache.order) do
		local p = cache.by[k]
		if p and (did == nil or p.did == did) then
			Model.preview_drop(cache, k)
		end
	end
	bump()
end

function M.stats(): any
	return { count = #cache.order, bytes = cache.bytes }
end

local function count(list: any): number
	return if type(list) == "table" then math.min(#list, 50) else 0
end

-- Takes a preview of session `key`'s live page. cb(preview?, why?)
function M.capture(key: string, cb: (any?, string?) -> ())
	local s = Live.get(key)
	if not s or not s.web then
		cb(nil, "Go live first: a preview is taken from the live page")
		return
	end
	if s.artifact or not Model.origin(Live.live_url(s)) then
		cb(nil, "Previews are for web and localhost pages")
		return
	end
	local D = dom()
	if not D then
		cb(nil, "Previews need the page inspector, which isn't in this build")
		return
	end
	Live.eval_in(key, Model.sensitive_probe(), function(n: any, err: string?)
		if err or type(n) ~= "number" then
			cb(nil, "The page didn't answer" .. (if err then ": " .. tostring(err) else ""))
			return
		end
		if n > 0 then
			cb(nil, "A password, payment or code field on this page has text in it. Clear it or leave the page, then take the preview.")
			return
		end
		local sess = D.new(s.web, "preview-" .. key, {
			eval = function(js: string, done: (any, string?) -> ())
				Live.eval_in(key, js, done)
			end,
			after = deps.after,
		})
		sess:call({ fn = "screenshot", scope = "viewport", scale = 1, redactEditable = true }, function(shot: any, err2: string?)
			if err2 then
				cb(nil, tostring(err2))
				return
			end
			if Live.get(key) ~= s then
				cb(nil, "The page closed before the preview was taken")
				return
			end
			local p, why = Model.preview_check(shot, s.scope, Live.live_url(s), if deps.now then deps.now() else nil)
			if not p then
				cb(nil, why)
				return
			end
			p.key = key
			p.did = s.did
			p.node_id = s.node_id
			p.device = s.device and s.device.id
			-- what the picture leaves blank (frames, cross-site media) and how
			-- many typed values it left out, as lane 20 reports them
			p.unsupported = count(shot.unsupported)
			p.redacted = tonumber(shot.redacted) or 0
			Model.preview_put(cache, key, p)
			bump()
			local u = if deps.decode == false then nil else ui_()
			if u and u.decode_image then
				pcall(function()
					u.decode_image(p.b64):after(function(bm: any)
						if cache.by[key] == p then
							p.bitmap = bm
							bump()
						end
					end, function() end)
				end)
			end
			cb(p, nil)
		end)
	end)
end

-- Lab settings of browser layer `id` (keepPreview, playLive): one undoable
-- change; turning Keep preview off removes the picture kept in the Design.
function M.set_lab(did: string, id: string, set: any, cb: ((boolean, string?) -> ())?)
	local done = cb or function() end
	service():call("browser_lab", { did = did, id = id, set = set }):after(function(r: any)
		if type(r) ~= "table" or r.error then
			done(false, if type(r) == "table" then r.error else "The layer couldn't be changed")
			return
		end
		done(true, nil)
	end, function(e: any)
		done(false, tostring(e))
	end)
end

-- Saves `key`'s memory preview into the Design on layer `id`. The service
-- keeps it only when the layer has Keep preview on.
function M.keep(key: string, did: string, id: string, cb: ((boolean, string?) -> ())?)
	local done = cb or function() end
	local p = cache.by[key]
	if not p then
		done(false, "Take a preview first")
		return
	end
	service():call("browser_lab", { did = did, id = id, keep = { base64 = p.b64, w = p.w, h = p.h, url = p.url, at = p.at } }):after(function(r: any)
		if type(r) ~= "table" or r.error then
			done(false, if type(r) == "table" then r.error else "The preview couldn't be kept")
			return
		end
		-- the Design draws it now; the memory copy would only cover it
		if cache.by[key] == p then
			Model.preview_drop(cache, key)
			bump()
		end
		done(true, nil)
	end, function(e: any)
		done(false, tostring(e))
	end)
end

-- Removes the picture kept in the Design for layer `id`.
function M.drop_kept(did: string, id: string, cb: ((boolean, string?) -> ())?)
	local done = cb or function() end
	service():call("browser_lab", { did = did, id = id, drop = true }):after(function(r: any)
		done(type(r) == "table" and not r.error, if type(r) == "table" then r.error else nil)
	end, function(e: any)
		done(false, tostring(e))
	end)
end

return M
