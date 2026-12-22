--!nonstrict
-- Lane 29 service extension: the web workspace's window calls (ws_*) and
-- the browser editor's /w/ routes on lane 28's review server.
-- (Contract: reports/29-contract.md.) service.luau's serve() fences window
-- writes through Workspace.fence_call (parity/p29_web_workspace.py).

local Designs = require("../designs")
local Edit = require("../edit")
local Ops = require("../ops")
local Resolve = require("../resolve")
local Layout = require("../layout")
local Scene = require("../scene")
local Images = require("../images")
local Icons = require("../icons")
local Ws = require("../workspace")
local Web = require("../web_workspace")

local M = { id = "29-web-workspace" }

local function lease_of(args: any): (any?, number?)
	local l = args.lease
	if type(l) ~= "table" then
		return nil, nil
	end
	local session = Ws.ident(l.session)
	if not session or string.sub(session, 1, 4) ~= "win:" then
		error("bad_params: a window lease names a window session", 0)
	end
	return Ws.who({ session = session, name = l.name, kind = "window" }), if type(l.token) == "number" then l.token else nil
end

local function window(args: any): any
	local who = Ws.who({ session = args.session, name = args.name, kind = "window" })
	if not who or string.sub(who.session, 1, 4) ~= "win:" then
		error("bad_params: needs a window session", 0)
	end
	return who
end

-- The roots as the browser lists them: id, name, box, version.
local function index(d: any): { any }
	local r = Resolve.new(d.doc, d.view_theme)
	local roots = r:roots(d.doc)
	Layout.run(roots)
	local out = {}
	for _, n in roots do
		local b = n.__box
		if b then
			table.insert(out, { id = n.id, name = n.name, t = n.type, box = { x = b.x, y = b.y, w = b.w, h = b.h }, v = d.rootv[n.id] or 0 })
		end
	end
	return out
end

local function links(d: any): any
	local ok, Library = pcall(function() return require("../library") end)
	if ok and type(Library) == "table" and Library.bind then
		local okb, l = pcall(Library.bind, d)
		if okb and type(l) == "table" then
			return l
		end
	end
	return Images.links(d.did)
end

-- Scene items of some roots (all when `ids` is nil), as the canvas gets them.
local function scene(d: any, ids: { string }?): { any }
	local r = Resolve.new(d.doc, d.view_theme)
	local resolved = r:roots(d.doc, ids)
	Layout.run(resolved)
	pcall(function()
		Icons.need(Icons.used(resolved))
	end)
	local images = links(d)
	local out = {}
	for _, root in resolved do
		local items = Scene.items(root, { images = images, icons = function(name, weight)
			return Icons.get(name, weight)
		end })
		table.insert(out, { id = root.id, v = d.rootv[root.id] or 0, nodes = items })
	end
	return out
end

-- The browser workspace address of a shared Design (no token: the person
-- opens their invite link there), when lane 28's server is known.
local function web_address(did: string): any
	local ok, Share = pcall(function() return require("../review_share") end)
	if not ok or type(Share) ~= "table" or type(Share.sid_of) ~= "function" or type(Share.url) ~= "function" then
		return nil
	end
	local okS, sid = pcall(Share.sid_of, did)
	if not okS or type(sid) ~= "string" then
		return nil
	end
	local okU, url = pcall(Share.url, sid)
	if not okU or type(url) ~= "string" then
		return nil
	end
	url = string.gsub(url, "#.*$", "")
	url = string.gsub(url, "/r/", "/w/", 1)
	return { url = url, sid = sid }
end

function M.install(env: any)
	local zeron, serve, emit, held, exclusive, tell_changed = env.zeron, env.serve, env.emit, env.held, env.exclusive, env.tell_changed
	Ws.bind({ zeron = zeron, Designs = Designs, Edit = Edit, Ops = Ops, emit = emit })

	-- ── window calls ────────────────────────────────────────────────────
	-- A window asks once for its session (tab/workspace_lease.luau): one
	-- unique session per window VM, allocated here, never from its clock.
	-- One allocation at a time across the service: the counter's read and
	-- write both wait on storage, and a window's call names no Design, so
	-- serve() runs it outside any Design's exclusive. exclusive() lets go
	-- also when the allocation fails. (A Design id never holds a space.)
	serve("ws_session", function()
		return exclusive(" ws29 window sessions", function()
			return { session = Ws.window_session() }
		end)
	end)
	serve("ws_open", function(args)
		local d = held(args.did)
		local who = window(args)
		-- The first window to open a Design edits it; the others view it
		-- read-only until it is free (the file format). A held lease of this session
		-- is kept.
		local s = Ws.status(d.did, who, args.token)
		if not s.held then
			s = Ws.claim(d.did, who, false)
		end
		return {
			lease = s, here = Ws.presence(d.did), stash = Ws.stashed(d.did, who), stash_rev = Ws.stash_rev(d.did, who), meta = Ws.meta(d.did),
			feed = Ws.feed_head(), handoff = Designs.kv_get("ws:handoff:" .. d.did),
		}
	end)
	serve("ws_lease", function(args)
		local d = held(args.did)
		local who = window(args)
		local action = args.action
		if action == "claim" or action == "takeover" then
			return { lease = Ws.claim(d.did, who, action == "takeover") }
		elseif action == "release" then
			Ws.release(d.did, who, args.token)
			return { lease = Ws.status(d.did, who) }
		elseif action == "leave" then
			Ws.release(d.did, who, args.token)
			Ws.leave(d.did, who)
			return {}
		end
		return { lease = Ws.beat(d.did, who, args.token), here = Ws.presence(d.did), stash = Ws.stashed(d.did, who), stash_rev = Ws.stash_rev(d.did, who) }
	end)
	serve("ws_state", function(args)
		local d = held(args.did)
		local who = window(args)
		return {
			lease = Ws.status(d.did, who, args.token), here = Ws.presence(d.did), stash = Ws.stashed(d.did, who),
			stash_rev = Ws.stash_rev(d.did, who), meta = Ws.meta(d.did), snapshots = Ws.snapshots(d.did), feed = Ws.feed(0, d.did, 40),
			head = Ws.feed_head(), handoff = Designs.kv_get("ws:handoff:" .. d.did),
			web = web_address(d.did),
		}
	end, true)
	serve("ws_feed", function(args)
		return { feed = Ws.feed(tonumber(args.since) or 0, if type(args.design) == "string" then args.design else nil, 100), head = Ws.feed_head() }
	end, true)
	serve("ws_workspace", function()
		return Ws.workspace()
	end, true)
	serve("ws_snapshots", function(args)
		return { snapshots = Ws.snapshots(held(args.did).did) }
	end, true)
	serve("ws_snapshot", function(args)
		local d = held(args.did)
		local who = Ws.who({ session = args.session or "win:x", name = args.name, kind = "window" })
		local row = Ws.snapshot(d, who, args.label)
		Ws.record({ did = d.did, name = d.name, version = d.version, who = who.name, label = "Saved snapshot " .. row.label })
		return { snapshot = row, snapshots = Ws.snapshots(d.did) }
	end)
	serve("ws_restore", function(args)
		local d = held(args.did)
		local n = tonumber(args.n)
		if not n then
			error("bad_params: needs a snapshot number", 0)
		end
		if args.copy == true then
			return Ws.restore(d, n, true)
		end
		local who, token = lease_of(args)
		if not who then
			error("bad_params: restoring needs the edit lease", 0)
		end
		Ws.fence(d.did, who, token)
		local r = Ws.restore(d, n, false)
		Ws.tell(d, r.change, who, "Restore snapshot", tell_changed)
		return { did = d.did, version = d.version }
	end)
	serve("ws_stash", function(args)
		local d = held(args.did)
		local stash, rev = Ws.stash(d.did, window(args), args.ops, args.label, args.base)
		return { stash = stash, stash_rev = rev }
	end)
	serve("ws_recover", function(args)
		local d = held(args.did)
		local who = window(args)
		if args.mode == "retry" then
			Ws.fence(d.did, who, args.token)
		end
		local r = Ws.recover(d, who, args.mode, args.ids)
		if args.mode == "retry" and not r.stale then
			Ws.tell(d, r.change, who, "Recovered changes", tell_changed)
			return { version = d.version, stash = r.stash, stash_rev = r.stash_rev }
		end
		return r
	end)
	-- A browser's offline changes (a .zhandoff file). No `did` in args: the
	-- Design is locked here, once.
	serve("ws_handoff_import", function(args)
		local h, why = Ws.read_handoff(args.text)
		if not h then
			error("bad_params: " .. tostring(why), 0)
		end
		local who = window(args)
		if h.did and Designs.exists(h.did) then
			return exclusive(h.did, function()
				local d = held(h.did)
				Ws.fence(d.did, who, args.token)
				local urls = {}
				for url, v in links(d) do
					if type(url) == "string" and type(v) == "string" and string.sub(v, 1, 4) == "img:" then
						urls[url] = true
					end
				end
				local r = Ws.apply(d, who, h.ops, "Browser changes", { urls = urls })
				Ws.tell(d, r.change, who, "Browser changes", tell_changed)
				return { did = d.did, name = d.name, version = d.version, applied = #r.applied, conflicts = r.conflicts }
			end)
		end
		error("not_found: the design these changes belong to is not in this workspace", 0)
	end)

	-- Agents read the workspace (and may save a snapshot). Their writes stay
	-- outside the window lease and are checked with expectedVersion.
	if type(zeron.tool) == "function" then
		zeron.tool({
			name = "design_workspace",
			run = function(args: any, call: any): any
				if type(args) ~= "table" or type(args.did) ~= "string" or not Designs.exists(args.did) then
					return { error = "Design not found" }
				end
				local d = held(args.did)
				local s = Ws.status(d.did, nil)
				local out: any = {
					did = d.did, name = d.name, version = d.version,
					editing = if s.holder then { name = s.holder.name, kind = s.holder.kind, idle = s.holder.idle } else nil,
					here = Ws.presence(d.did), activity = Ws.feed(0, d.did, 20), snapshots = Ws.snapshots(d.did),
				}
				if args.action == "snapshot" then
					out.snapshot = exclusive(d.did, function()
						local row = Ws.snapshot(d, { name = "Agent", kind = "agent" }, args.label)
						Ws.record({ did = d.did, name = d.name, version = d.version, by = "agent", who = "Agent", label = "Saved snapshot " .. row.label })
						return row
					end)
				elseif args.action ~= nil then
					out.error = "action is snapshot or omitted"
				end
				return out
			end,
		})
	end

	-- ── the browser editor, on lane 28's server ─────────────────────────
	local ok, Share = pcall(function() return require("../review_share") end)
	if not ok or type(Share) ~= "table" or type(Share.route) ~= "function" then
		print("Design Lab web workspace: review sharing is not available, browser editing is off")
		return
	end
	local okA, assets = pcall(function() return require("../web_assets") end)
	Web.bind({
		zeron = zeron, Ws = Ws, Designs = Designs, Share = Share, held = held, exclusive = exclusive,
		tell_changed = tell_changed, emit = emit, scene = scene, index = index, links = links,
		image = function(key)
			return Images.get(key)
		end,
		put_image = function(base64)
			return Images.put(base64)
		end,
		link_image = function(did, url, key)
			Images.link(did, url, key)
		end,
		assets = if okA and type(assets) == "table" then assets else { js = "", css = "" },
	})
	Share.route("/w/", Web.handle)
	if Share.on then
		Share.on(Web.on_share)
	end
end

return M
