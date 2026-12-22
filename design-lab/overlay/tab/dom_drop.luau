--!nonstrict
-- Lane 20: drag an inspected element from the browser's Inspect panel onto the
-- board. The panel's element header is the drag source (`payload`); the board
-- canvas (patched by parity/p20_dom_bridge.py) asks `accepts` and hands the
-- drop point in board coordinates and the frame under it to `drop`, which
-- captures that element from the same live page and imports it there as
-- editable layers in one undo step.
--
-- The gesture is the person's own (agents never drag), so it needs no agent
-- consent; it is refused when the page it came from is no longer the same
-- live session (another session, a new consent epoch, another origin).
-- A drag can't start inside the page itself: the web view is a native view
-- and the host takes no drags out of it (see reports/20-acceptance.md).
local M = {}

M.KIND = "zeron-dom-element"

local function key_of(url: any): string
	if type(url) ~= "string" then
		return "page"
	end
	return string.match(url, "^%a[%w+.-]*://[^/?#]+") or url
end

local function live_url(s: any): string?
	local ok, u = pcall(function()
		return s.web.url
	end)
	if ok and type(u) == "string" and u ~= "" then
		return u
	end
	return s.url
end

-- What the panel's element header carries: plain values only.
function M.payload(info: any, cur: any, mode: string?): any?
	if type(info) ~= "table" or type(info.ref) ~= "string" or type(cur) ~= "table" or type(cur.key) ~= "string" then
		return nil
	end
	local box = type(info.box) == "table" and info.box or {}
	return {
		kind = M.KIND,
		ref = info.ref,
		selector = if type(info.selector) == "string" then info.selector else nil,
		title = tostring(info.component or info.element or info.tag or "Element"),
		w = tonumber(box.width) or 0,
		h = tonumber(box.height) or 0,
		key = cur.key,
		epoch = cur.epoch,
		origin = key_of(live_url(cur)),
		mode = if mode == "responsive" then "responsive" else "fixed",
	}
end

function M.accepts(p: any): boolean
	return type(p) == "table" and p.kind == M.KIND and type(p.ref) == "string" and type(p.key) == "string"
end

-- The live session the payload came from, if it is still that page.
function M.source(p: any, live: any): (any?, string?)
	if not live then
		return nil, "No live browser"
	end
	local s = if type(live.get) == "function" then live.get(p.key) else nil
	if s == nil and type(live.current) == "function" then
		local cur = live.current()
		s = if cur and cur.key == p.key then cur else nil
	end
	if not s or not s.web then
		return nil, "The page is no longer live"
	end
	if s.epoch ~= p.epoch or key_of(live_url(s)) ~= p.origin then
		return nil, "The page changed since the element was picked: pick it again"
	end
	return s, nil
end

-- at = { did, x, y (board), target (frame id or "") }
-- deps = { live, session_for(web, origin) -> session, service, toast(title, body?, tone?) }
function M.drop(p: any, at: any, deps: any): boolean
	local toast = deps.toast or function() end
	if not M.accepts(p) then
		return false
	end
	if type(at) ~= "table" or type(at.did) ~= "string" or type(at.x) ~= "number" or type(at.y) ~= "number"
		or at.x ~= at.x or at.y ~= at.y then
		toast("Add to board failed", "Open a Design first", "danger")
		return false
	end
	local s, why = M.source(p, deps.live)
	if not s then
		toast("Add to board failed", why, "danger")
		return false
	end
	local session = deps.session_for(s.web, p.origin)
	session:call({ fn = "capture", scope = "element", ref = p.ref, selector = p.selector }, function(cap: any, err: string?)
		if err then
			toast("Capture failed", err, "danger")
			return
		end
		-- the page may have moved on while it captured
		local again, why2 = M.source(p, deps.live)
		if not again then
			toast("Add to board failed", why2, "danger")
			return
		end
		local args: any = { did = at.did, capture = cap, mode = p.mode, drop_x = at.x, drop_y = at.y }
		if type(at.target) == "string" and at.target ~= "" then
			args.target = at.target
		end
		deps.service:call("dom_import", args, { timeout = 120 }):after(function(r: any)
			if type(r) ~= "table" or r.error then
				toast("Add to board failed", if type(r) == "table" then r.error else "No answer", "danger")
				return
			end
			toast(`Added {r.layers or 0} layers`, if r.warnings and r.warnings[1] then r.warnings[1] else nil)
			if deps.done then
				deps.done(r)
			end
		end, function(e: any)
			toast("Add to board failed", tostring(e), "danger")
		end)
	end)
	return true
end

-- The board's drop handlers (canvas patch): wired to the plugin's modules.
function M.board_accepts(p: any): boolean
	return M.accepts(p)
end

function M.board_drop(p: any, at: any)
	local okl, Live = pcall(function()
		return require("./browser_live")
	end)
	local Session = require("./dom_session")
	local zeron = require("../zeron")("design-lab")
	M.drop(p, at, {
		live = if okl then Live else nil,
		session_for = Session.for_web,
		service = zeron.service(),
		toast = function(title: string, body: string?, tone: string?)
			local ok = pcall(function()
				require("./toast").show({ title = title, body = body, tone = tone :: any })
			end)
			if not ok then
				zeron.toast(title .. (if body then ": " .. body else ""))
			end
		end,
	})
end

return M
