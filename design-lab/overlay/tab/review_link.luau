--!nonstrict
-- Lane 28: the owner's review link panel (audit 208–212). Publishes
-- read-only revisions, shows the resource checklist and upload progress,
-- manages access (link or restricted, rules, invites, requests), per-link
-- rights, rotation, revocation, withdrawal and one-step undo of access
-- changes. All state lives in the service (engine/review_share.luau).
local ui = require("./pointer").ui
local Kit = require("./kit")
local Look = require("./look")
local Toast = require("./toast")
local zeron = require("../zeron")("design-lab")

local M = {}
M.START = "zeron plugin design-review"

local function toast(title: string, body: string?, tone: string?)
	pcall(Toast.show, { title = title, body = body, tone = tone })
end

local function why(err: any): string
	local s = tostring(if type(err) == "table" then (err.message or err.error) else err)
	s = string.gsub(s, "^bad_params: ", "")
	s = string.gsub(s, "^.-:%d+: ", "")
	return s
end

local function copy(text: string, what: string)
	if pcall(ui.clipboard.write, text) then
		toast(what .. " copied", nil, "success")
	else
		toast("Could not copy", "Select the text and copy it manually", "danger")
	end
end

function M.call(method: string, args: any, done: ((any) -> ())?, label: string?)
	zeron.service():call(method, args, { timeout = 600 }):after(function(r)
		if type(r) == "table" and r.error and not r.needsConfirm then
			toast((label or "Review link") .. " failed", why(r.error), "danger")
		end
		if done then
			done(r)
		end
	end, function(err)
		toast((label or "Review link") .. " failed", why(err), "danger")
	end)
end

local STATUS = {
	ok = { "check", "Ready" }, still = { "image", "Still" }, inert = { "lock", "Inert" }, fallback = { "alert", "Fallback" },
	missing = { "alert", "Missing" }, remote = { "cloud", "Remote" }, unhashed = { "clock", "Pending" }, pending = { "clock", "Pending" },
}
local KIND = { image = "Picture", font = "Font", shader = "Shader", script = "Script", library = "Library" }

local function chip(L: any, text: string, tone: string?)
	local fg = if tone == "danger" then L.danger elseif tone == "accent" then L.accent_fg or L.accent else L.pre
	local bg = if tone == "danger" then "#f8717126" elseif tone == "accent" then (L.accent_soft or L.field) else L.field
	return ui.div {
		h = 18, px = 6, rounded = 9, items = "center", shrink = 0, bg = bg,
		ui.text { text, text_size = 11, color = fg, font = Look.UI, weight = 500 },
	}
end

local function when(t: any): string
	if type(t) ~= "number" then
		return ""
	end
	return os.date("%b %d %H:%M", t)
end

local function label(L: any, s: string, o: any?)
	return Kit.text(L, s, o)
end

local function small_btn(L: any, o: any)
	return Kit.button(L, { id = o.id, label = o.label, icon = o.icon, on_click = o.on_click, kind = o.kind or "ghost", h = 24, disabled = o.disabled })
end

-- A stable text for a state table (keys sorted), to skip identical polls.
function M.sig(v: any): string
	local t = type(v)
	if t ~= "table" then
		return tostring(v)
	end
	local keys = {}
	for k in v do
		table.insert(keys, tostring(k))
	end
	table.sort(keys)
	local out = {}
	for _, k in keys do
		local x = v[k]
		if x == nil then
			x = v[tonumber(k) :: any]
		end
		-- (the server's last-seen second changes every poll: only on/off matters)
		if k ~= "seen" then
			table.insert(out, k .. "=" .. M.sig(x))
		end
	end
	return "{" .. table.concat(out, ",") .. "}"
end

-- props = { L, source }
function M.Panel(props: any)
	local L = props.L
	local source = props.source
	return ui.component(function()
		local st = ui.use_state(nil :: any)
		local ver = ui.use_state(0)
		local reveal = ui.use_state(nil :: any) -- {url, label}: a token shown once
		local confirm = ui.use_state(nil :: any) -- publish needs confirmation (missing resources)
		local deps = ui.use_state(nil :: any)
		local open_deps = ui.use_state(false)
		local busy = ui.use_state(false)
		local function bump()
			ver:set(ver:peek() + 1)
		end
		local last = ""
		local function refresh()
			local did = source.did
			if not did then
				return
			end
			zeron.service():call("share_state", { did = did }):after(function(r)
				if type(r) == "table" then
					-- rebuild only on a change, so a field being typed in keeps focus
					local s = M.sig(r)
					st:set(r)
					if s ~= last then
						last = s
						bump()
					end
				end
			end, function() end)
		end
		refresh()
		ui.every(2000, refresh)
		local function act(method: string, args: any, lbl: string, after: ((any) -> ())?)
			args.did = source.did
			M.call(method, args, function(r)
				if after then
					after(r)
				end
				refresh()
			end, lbl)
		end
		local function publish(force: boolean)
			busy:set(true)
			bump()
			act("share_publish", { force = force }, "Publish", function(r)
				busy:set(false)
				if type(r) == "table" and r.needsConfirm then
					confirm:set(r.deps)
					deps:set(r.deps)
					open_deps:set(true)
				elseif type(r) == "table" and r.n then
					confirm:set(nil)
					toast("Revision " .. r.n .. " published", nil, "success")
				end
				bump()
			end)
		end
		local function scan()
			act("share_scan", {}, "Check resources", function(r)
				if type(r) == "table" and r.items then
					deps:set(r)
					open_deps:set(true)
					bump()
				end
			end)
		end
		local function created(r: any, what: string)
			if type(r) == "table" and r.token then
				if r.url then
					reveal:set({ url = r.url, label = what })
					copy(r.url, "Link")
				else
					reveal:set({ url = "/r/<sid>#k=" .. r.token, label = what, offline = true })
				end
				bump()
			end
		end

		local function build()
			local s = st:peek() or {}
			local server = s.server or {}
			local share = s.share
			local job = s.job
			local col: any = { id = "review-link", w_full = true, gap = 8 }

			-- server
			local head: any = { w_full = true, gap = 6, items = "center", h = 24,
				Kit.icon("link", 14, L.pre), label(L, "Review link", { weight = 600, size = 12 }), ui.div { grow = 1 } }
			table.insert(head, chip(L, if server.running then "Server on" else "Server off", if server.running then "accent" else nil))
			if share and share.undo then
				table.insert(head, Kit.icon_btn(L, { id = "review-undo", icon = "undo", label = "Undo " .. share.undo, size = 24,
					on_click = function()
						act("share_undo", {}, "Undo", function(r)
							if r and r.undone then
								toast("Undid " .. string.lower(r.label or "change"))
							end
						end)
					end }))
			end
			table.insert(col, ui.row(head))
			if not server.running then
				table.insert(col, ui.row { w_full = true, gap = 6, items = "center",
					ui.div { grow = 1, min_w = 0, label(L, M.START, { mono = true, size = 11, color = L.pre, truncate = true }) },
					Kit.icon_btn(L, { id = "review-copy-start", icon = "copy", label = "Copy server command", size = 24,
						on_click = function() copy(M.START, "Command") end }) })
			elseif share and share.address then
				table.insert(col, label(L, share.address, { mono = true, size = 11, color = L.pre, truncate = true }))
			end

			-- token shown once
			local rv = reveal:peek()
			if rv then
				table.insert(col, ui.column { id = "review-reveal", w_full = true, gap = 6, p = 8, rounded = 8, bg = L.accent_soft or L.field,
					ui.row { w_full = true, gap = 6, items = "center",
						label(L, rv.label, { weight = 600 }), ui.div { grow = 1 }, chip(L, "Shown once", "accent"),
						Kit.icon_btn(L, { id = "review-reveal-close", icon = "x", label = "Hide link", size = 24,
							on_click = function()
								reveal:set(nil)
								bump()
							end }) },
					ui.row { w_full = true, gap = 6, items = "center",
						ui.div { grow = 1, min_w = 0, label(L, rv.url, { mono = true, size = 11, truncate = true }) },
						Kit.icon_btn(L, { id = "review-reveal-copy", icon = "copy", label = "Copy link", size = 24,
							on_click = function() copy(rv.url, "Link") end }) },
				})
			end

			-- snapshot and publishing
			local revs = share and share.revisions or {}
			local latest = revs[1]
			local pub: any = { w_full = true, gap = 6, items = "center",
				label(L, if latest then "Revision " .. latest.n else "Not published", { weight = 500 }),
				if latest then label(L, when(latest.at), { color = L.pre, size = 11, truncate = true }) else ui.div {},
				ui.div { grow = 1 } }
			table.insert(col, ui.row(pub))
			local running = (job and job.state == "running") or busy:peek()
			if job and job.state == "running" and (job.total or 0) > 0 then
				local frac = math.clamp((job.done or 0) / math.max(1, job.total), 0, 1)
				table.insert(col, ui.column { id = "review-progress", w_full = true, gap = 4,
					label(L, (if job.stage == "frames" then "Rendering screens" else "Uploading ") .. (if job.stage == "frames" then "" else (job.done .. " of " .. job.total)), { size = 11, color = L.pre }),
					ui.div { w_full = true, h = 4, rounded = 2, bg = L.field,
						ui.div { w = string.format("%d%%", math.floor(frac * 100)), h = 4, rounded = 2, bg = L.accent } } })
			end
			if job and job.state == "failed" then
				table.insert(col, ui.row { id = "review-failed", w_full = true, gap = 6, items = "center",
					Kit.icon("alert", 14, L.danger),
					ui.div { grow = 1, min_w = 0, label(L, job.error or "Publishing stopped", { size = 11, color = L.danger, truncate = true }) },
					small_btn(L, { id = "review-retry", label = "Retry", icon = "refresh", on_click = function() publish(true) end }) })
			end
			local need = confirm:peek()
			if need then
				table.insert(col, ui.row { id = "review-confirm", w_full = true, gap = 6, items = "center",
					Kit.icon("alert", 14, L.danger),
					ui.div { grow = 1, min_w = 0, label(L, need.missing .. " missing", { size = 11, color = L.danger }) },
					small_btn(L, { id = "review-publish-anyway", label = "Publish anyway", on_click = function() publish(true) end }) })
			end
			table.insert(col, ui.row { w_full = true, gap = 6,
				Kit.button(L, { id = "review-publish", label = if latest then "Publish update" else "Publish", icon = "cloud",
					kind = "primary", grow = 1, disabled = running, on_click = function() publish(false) end }),
				Kit.icon_btn(L, { id = "review-check", icon = "refresh", label = "Check resources", size = 28, on_click = scan }) })

			-- resources checklist
			local dl = deps:peek()
			if dl and open_deps:peek() then
				local rows: any = { id = "review-deps", w_full = true, gap = 2 }
				table.insert(rows, ui.row { w_full = true, h = 22, items = "center", gap = 6,
					label(L, "Resources", { weight = 500 }), ui.div { grow = 1 },
					if dl.missing > 0 then chip(L, dl.missing .. " missing", "danger") else chip(L, #dl.items .. " ready"),
					Kit.icon_btn(L, { id = "review-deps-close", icon = "x", label = "Hide resources", size = 24,
						on_click = function()
						open_deps:set(false)
						bump()
					end }) })
				if #dl.items == 0 then
					table.insert(rows, label(L, "No external resources", { size = 11, color = L.pre }))
				end
				for i, row in dl.items do
					if i > 40 then
						table.insert(rows, label(L, (#dl.items - 40) .. " more", { size = 11, color = L.pre }))
						break
					end
					local meta = STATUS[row.status] or { "info", row.status }
					local bad = row.status == "missing" or row.status == "remote"
					table.insert(rows, ui.row { w_full = true, h = 24, gap = 6, items = "center",
						tooltip = row.note or row.sha256,
						Kit.icon(meta[1], 13, if bad then L.danger else L.pre),
						label(L, KIND[row.kind] or row.kind, { size = 11, color = L.pre }),
						ui.div { grow = 1, min_w = 0, label(L, row.ref, { size = 11, truncate = true }) },
						chip(L, meta[2], if bad then "danger" else nil) })
				end
				table.insert(col, ui.column(rows))
			end

			if not share then
				return ui.column(col)
			end

			-- access
			table.insert(col, ui.div { w_full = true, h = 1, bg = L.line })
			table.insert(col, label(L, "Access", { weight = 500 }))
			table.insert(col, Kit.seg(L, {
				value = function() return share.policy end,
				options = { { value = "link", label = "Anyone with link", tip = "Anyone with a link" },
					{ value = "restricted", label = "Restricted", tip = "Invited and approved people only" } },
				commit = function(v) act("share_policy", { policy = v }, "Access") end,
			}))
			if share.policy == "restricted" then
				local text = {}
				for _, r in share.rules or {} do
					table.insert(text, r.value)
				end
				table.insert(col, Kit.field(L, {
					id = "review-rules", icon = "search", tip = "Who may request access: emails or domains, comma separated",
					placeholder = "Who may request: emails, domains", mono = false,
					value = function() return table.concat(text, ", ") end,
					commit = function(t)
						local rules = {}
						for part in string.gmatch(t, "[^,%s]+") do
							table.insert(rules, { kind = if string.find(part, "@", 2, true) then "email" else "domain", value = part })
						end
						act("share_policy", { rules = rules }, "Access rules")
					end,
				}))
			end

			-- links
			local links: any = { id = "review-links", w_full = true, gap = 6 }
			for _, l in share.links or {} do
				local off = l.revoked ~= nil
				local name = l.label or (if l.kind == "invite" then l.email else "Anyone with link")
				local row: any = { w_full = true, gap = 4, p = 6, rounded = 8, bg = L.field, opacity = if off then 0.55 else 1 }
				table.insert(row, ui.row { w_full = true, gap = 6, items = "center", h = 20,
					Kit.icon(if l.kind == "invite" then "message" else "link", 13, L.pre),
					ui.div { grow = 1, min_w = 0, label(L, name, { size = 12, truncate = true, weight = 500 }) },
					if off then chip(L, "Revoked", "danger") else chip(L, tostring(l.sessions or 0) .. " open") })
				if not off then
					local function right(key: string, title: string)
						return Kit.check(L, { id = "review-" .. l.id .. "-" .. key, label = title,
							get = function() return l.rights[key] == true end,
							set = function(on)
								local r = table.clone(l.rights)
								r[key] = on
								if key == "edit" and on then r.live = true end
								if key == "live" and not on then r.edit = false end
								act("share_link", { action = "update", id = l.id, rights = r }, "Rights")
							end })
					end
					local rights: any = { w_full = true, gap = 8, wrap = true, items = "center",
						right("comment", "Comment"), right("download", "Download") }
					if l.kind == "invite" then
						table.insert(rights, right("live", "Live"))
						table.insert(rights, right("edit", "Edit"))
					end
					table.insert(row, ui.row(rights))
					table.insert(row, ui.row { w_full = true, gap = 4,
						small_btn(L, { id = "review-" .. l.id .. "-rotate", label = "New key", icon = "refresh",
							on_click = function()
								act("share_link", { action = "rotate", id = l.id }, "New key", function(r) created(r, name) end)
							end }),
						ui.div { grow = 1 },
						small_btn(L, { id = "review-" .. l.id .. "-revoke", label = "Revoke", icon = "trash", kind = "danger",
							on_click = function() act("share_link", { action = "revoke", id = l.id }, "Revoke") end }) })
				end
				table.insert(links, ui.column(row))
			end
			table.insert(col, ui.column(links))
			local invite_email = ""
			local add_row: any = { w_full = true, gap = 6, items = "center" }
			if share.policy ~= "restricted" then
				table.insert(add_row, small_btn(L, { id = "review-new-link", label = "New link", icon = "plus", kind = "secondary",
					disabled = not server.seeded,
					on_click = function()
						act("share_link", { action = "create", kind = "anyone", rights = { comment = true } }, "New link",
							function(r) created(r, "Anyone with link") end)
					end }))
			end
			table.insert(col, ui.row(add_row))
			table.insert(col, Kit.field(L, {
				id = "review-invite", icon = "message", tip = "Invite by email: press Enter", placeholder = "Invite by email",
				mono = false, value = function() return invite_email end,
				commit = function(t)
					if t == "" then return end
					if not server.seeded then
						toast("Start the review server first", M.START, "danger")
						return
					end
					act("share_link", { action = "create", kind = "invite", email = t, rights = { comment = true } }, "Invite",
						function(r) created(r, t) end)
				end,
			}))

			-- requests
			local reqs = share.requests or {}
			if #reqs > 0 then
				local list: any = { id = "review-requests", w_full = true, gap = 4, label(L, "Requests", { weight = 500 }) }
				for _, q in reqs do
					if q.status == "pending" then
						table.insert(list, ui.column { w_full = true, gap = 4, p = 6, rounded = 8, bg = L.field,
							ui.row { w_full = true, gap = 6, items = "center",
								ui.div { grow = 1, min_w = 0, label(L, q.name .. " <" .. q.email .. ">", { size = 12, truncate = true }) },
								chip(L, "Unverified") },
							ui.row { w_full = true, gap = 4,
								if q.matches then ui.div {} else chip(L, "Outside rules", "danger"),
								ui.div { grow = 1 },
								small_btn(L, { id = "review-" .. q.id .. "-deny", label = "Deny", kind = "danger",
									on_click = function() act("share_request", { id = q.id, decision = "deny" }, "Deny") end }),
								small_btn(L, { id = "review-" .. q.id .. "-approve", label = "Approve", icon = "check", kind = "secondary",
									on_click = function()
										act("share_request", { id = q.id, decision = "approve", rights = { comment = true } }, "Approve")
									end }) } })
					elseif q.status == "approved" then
						table.insert(list, ui.row { w_full = true, gap = 6, items = "center", h = 24,
							Kit.icon("check", 13, L.pre),
							ui.div { grow = 1, min_w = 0, label(L, q.email, { size = 11, truncate = true }) },
							small_btn(L, { id = "review-" .. q.id .. "-remove", label = "Remove", kind = "danger",
								on_click = function() act("share_request", { id = q.id, decision = "remove" }, "Remove") end }) })
					end
				end
				table.insert(col, ui.column(list))
			end

			-- revisions
			if #revs > 0 then
				local list: any = { id = "review-revisions", w_full = true, gap = 2, label(L, "Revisions", { weight = 500 }) }
				for i, r in revs do
					if i > 12 then
						break
					end
					table.insert(list, ui.row { w_full = true, h = 24, gap = 6, items = "center", opacity = if r.withdrawn then 0.55 else 1,
						label(L, "Revision " .. r.n, { size = 11 }),
						ui.div { grow = 1, min_w = 0, label(L, when(r.at), { size = 11, color = L.pre, truncate = true }) },
						if r.missing > 0 then chip(L, r.missing .. " missing", "danger") else ui.div {},
						Kit.icon_btn(L, { id = "review-rev-" .. r.n, icon = if r.withdrawn then "eye" else "x", size = 24,
							label = (if r.withdrawn then "Restore revision " else "Withdraw revision ") .. r.n,
							on_click = function()
								act("share_withdraw", { n = r.n, withdrawn = not r.withdrawn }, "Revision")
							end }) })
				end
				table.insert(col, ui.column(list))
			end
			table.insert(col, ui.row { w_full = true,
				small_btn(L, { id = "review-stop", label = "Stop sharing", icon = "lock", kind = "danger",
					on_click = function() act("share_stop", {}, "Stop sharing", function() reveal:set(nil) end) end }) })
			return ui.column(col)
		end
		return ui.presence(function(): string
			return tostring(ver:get())
		end, function()
			return build()
		end, { w_full = true })
	end)({})
end

-- For the palette (tab/ext/p28_review.luau).
function M.publish(did: string, done: (any) -> ())
	M.call("share_publish", { did = did, force = false }, done, "Publish")
end

return M
