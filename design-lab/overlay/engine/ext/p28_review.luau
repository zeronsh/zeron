--!nonstrict
local SavedNames = require("../saved_names")
-- Lane 28: browser review links. Installs engine/review_share.luau in the
-- service: `review_http` for the loopback server (zeron plugin
-- design-review) and the owner's `share_*` calls for the Lab window.
-- Contract: reports/review.md.
local Share = require("../review_share")
local Web = require("../review_web")
local Designs = require("../designs")
local Images = require("../images")
local Comments = require("../comments")
local Files = require("../files")
local Export = require("../export")
local Library = require("../library")

local function fonts_known(): { [string]: boolean }
	local known = {}
	pcall(function()
		for _, fams in require("../boot").loaded do
			for _, f in fams do
				known[string.lower(f)] = true
			end
		end
	end)
	pcall(function()
		local W = require("../webfonts")
		for _, k in W.loaded_keys do
			known[string.lower(k.family)] = true
		end
		for _, k in W.bundled() do
			if type(k.family) == "string" then
				known[string.lower(k.family)] = true
			end
		end
	end)
	return known
end

local function install(env: any)
	local z, serve, emit = env.zeron, env.serve, env.emit
	local held, exclusive = env.held, env.exclusive
	local known: any = nil
	Share.bind({
		store = Share.db_store(z),
		json = z.json,
		sha256 = Images.sha256,
		decode64 = Images.decode64,
		sleep = function()
			z.sleep(0):await()
		end,
		now = os.time,
		held = held,
		exclusive = exclusive,
		comments = Comments,
		write = Files.write,
		read = function(text)
			local doc, warnings = Files.read(z, text)
			assert(doc, warnings and warnings[1] or "Snapshot could not be read")
			return doc
		end,
		-- `did`: the published Design, for its pictures' pixel sizes (lane 12's
		-- crop geometry); the snapshot doc is read back from text, so the
		-- export can't find its open Design itself.
		html = function(doc, ids, did)
			local sizes = nil
			if type(did) == "string" then
				local ok, links = pcall(function()
					return Images.links(did)
				end)
				sizes = if ok then links else nil
			end
			return Export.html(doc, ids, { scaffold = true, css = "css", sizes = sizes })
		end,
		links = function(d)
			return Library.bind(d)
		end,
		image = function(key)
			local img = Images.get(key)
			return if img then { mime = img.mime, base64 = img.base64 } else nil
		end,
		font_known = function(family)
			known = known or fonts_known()
			return known[string.lower(family)] == true
		end,
		project_sources = function(did)
			local ok, sources = pcall(function()
				local row = Designs.sql.query(("SELECT sources FROM " .. SavedNames.PROJECTS_TABLE .. " WHERE did = ?"), { did })[1]
				return if row and type(row.sources) == "string" then z.json.decode(row.sources) else nil
			end)
			return if ok and type(sources) == "table" then sources else {}
		end,
		emit = emit,
		shell = Web,
	})

	local function did_of(args)
		assert(type(args.did) == "string" and Designs.exists(args.did), "Design not found")
		return args.did
	end

	-- The loopback server's only entry. `safe`: no design lock is taken here;
	-- writes take `exclusive(did)` themselves after a fresh grant check.
	serve("review_http", function(args)
		return Share.http(args)
	end, true)

	serve("share_state", function(args)
		return Share.state(did_of(args))
	end, true)
	serve("share_scan", function(args)
		local did = did_of(args)
		return Share.deps(held(did))
	end, true)
	serve("share_publish", function(args)
		known = nil
		return Share.publish(did_of(args), { force = args.force == true, note = args.note })
	end, true)
	serve("share_link", function(args)
		local did = did_of(args)
		local a = args.action
		if a == "create" then
			return Share.link_create(did, { kind = args.kind, email = args.email, rights = args.rights, label = args.label, expires = args.expires })
		elseif a == "update" then
			return Share.link_update(did, args.id, { rights = args.rights, label = args.label })
		elseif a == "rotate" then
			return Share.link_rotate(did, args.id)
		elseif a == "revoke" then
			return Share.link_revoke(did, args.id)
		end
		error("bad_params: action is create, update, rotate or revoke", 0)
	end, true)
	serve("share_policy", function(args)
		return Share.policy(did_of(args), args.policy, args.rules)
	end, true)
	serve("share_request", function(args)
		return Share.decide(did_of(args), args.id, args.decision, args.rights)
	end, true)
	serve("share_withdraw", function(args)
		return Share.withdraw(did_of(args), tonumber(args.n) or -1, args.withdrawn ~= false)
	end, true)
	serve("share_stop", function(args)
		return Share.stop(did_of(args))
	end, true)
	serve("share_undo", function(args)
		return Share.undo(did_of(args))
	end, true)
	-- New guest threads reach the window's comment list.
	Share.on(function(ev)
		if ev.action == "comment" then
			emit("comments", { did = ev.did, by = "review", action = "web" })
		end
	end)
end

return { id = "28-review", install = install }
