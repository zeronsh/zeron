--!strict

local auth = require("@account/auth")
local multiplayer = require("@account/multiplayer")
local route = require("@app/screens/shell/route")
local settings_store = require("@app/screens/settings/store")

local M = {}

local calls = ui.state("multiplayer_stub_calls", {} :: { string })
local shares_map = ui.state("multiplayer_stub_shares", {} :: { [string]: multiplayer.ShareSummary })
local share_order = ui.state("multiplayer_stub_order", {} :: { string })
local presence_map = ui.state("multiplayer_stub_presence", {} :: { [string]: { multiplayer.PresenceMember } })
local comments_map = ui.state("multiplayer_stub_comments", {} :: { [string]: { multiplayer.ChatComment } })
local active_chat = ui.state("multiplayer_stub_active_chat", nil :: string?)
local next_seq = 100

local function log(entry: string)
	calls:push(entry)
end

local function settled(value: any, word: string?): any
	local p = { done = true }
	function p.after(_self: any, ok: ((any) -> ())?, bad: ((any) -> ())?)
		if word then
			if bad then
				bad({ message = word })
			end
		elseif ok then
			ok(value)
		end
	end
	return p
end

local function my_user_id(): string
	local me: any = auth.user:peek()
	if me and type(me.id) == "string" and me.id ~= "" then
		return me.id
	end
	return "user_ada"
end

local function sync()
	local map = shares_map:peek()
	local order = share_order:peek()
	local list: { multiplayer.ShareSummary } = {}
	for _, id in order do
		if map[id] then
			table.insert(list, table.clone(map[id]))
		end
	end
	multiplayer.shares_now:set({
		shares = list,
		state = "ready",
	})

	local chat_id = active_chat:peek()
	if chat_id and chat_id ~= "" then
		local p = presence_map:peek()[chat_id] or {}
		local c = comments_map:peek()[chat_id] or {}
		multiplayer.presence_now:set({
			chat_id = chat_id,
			members = table.clone(p),
			state = "ready",
		})
		multiplayer.comments_now:set({
			chat_id = chat_id,
			comments = table.clone(c),
			state = "ready",
		})
	else
		multiplayer.presence_now:set({
			chat_id = nil,
			members = {},
			state = "idle",
		})
		multiplayer.comments_now:set({
			chat_id = nil,
			comments = {},
			state = "idle",
		})
	end
end

ui.effect(function()
	local cur = route.current:get()
	local next_id = if cur.name == "session" then cur.session else nil
	if active_chat:peek() ~= next_id then
		active_chat:set(next_id)
		sync()
	end
end)

local function clone_share(s: multiplayer.ShareSummary): multiplayer.ShareSummary
	local copy = table.clone(s)
	copy.members = if s.members then table.clone(s.members) else {}
	return copy
end

local function upsert_share(s: multiplayer.ShareSummary)
	local map = table.clone(shares_map:peek())
	local order = table.clone(share_order:peek())
	map[s.chat_id] = s
	if not table.find(order, s.chat_id) then
		table.insert(order, s.chat_id)
	end
	shares_map:set(map)
	share_order:set(order)
	sync()
end

local function check_policy(host_kind: string, org_role: string?, adding_driver: boolean?): string?
	local policies: any = settings_store.policies:peek()
	local whole_org = if policies and policies.allowWholeOrgShare ~= nil then policies.allowWholeOrgShare == true else true
	local local_drivers = if policies and policies.allowLocalHostDrivers ~= nil then policies.allowLocalHostDrivers == true else true
	if org_role and org_role ~= "none" and not whole_org then
		return "policy_denied"
	end
	if host_kind == "local" and (org_role == "driver" or adding_driver == true) and not local_drivers then
		return "policy_denied"
	end
	return nil
end

local mp = multiplayer :: any

mp.get_share = function(chat_id: string): any
	log(`multiplayer.get_share:{chat_id}`)
	local s = shares_map:peek()[chat_id]
	return settled({ share = if s then clone_share(s) else nil })
end

mp.update_share = function(params: { [string]: any }): any
	local chat_id = tostring(params.chat_id or params.chatId or "")
	local org_role = params.org_role or params.orgRole
	log(`multiplayer.update_share:{chat_id}:{tostring(org_role or "-")}:lw={tostring(params.local_write_opt_in)}:lt={tostring(params.local_terminal_opt_in)}:oa={tostring(params.owner_only_approvals)}`)
	if chat_id == "" then
		return settled(nil, "invalid")
	end
	local prev = shares_map:peek()[chat_id]
	local host_kind = tostring(params.host_kind or (if prev then prev.host_kind else "local"))
	local adding_driver = false
	if type(params.members) == "table" then
		for _, entry in params.members do
			if type(entry) == "table" and entry.role == "driver" then
				adding_driver = true
			end
		end
	end
	local denied = check_policy(host_kind, org_role, adding_driver)
	if denied then
		return settled(nil, denied)
	end
	local s: multiplayer.ShareSummary = if prev
		then clone_share(prev)
		else {
			chat_id = chat_id,
			org_id = "org_1",
			owner_user_id = my_user_id(),
			host_device_id = params.host_device_id or "mac",
			host_kind = host_kind :: multiplayer.HostKind,
			space_id = params.space_id,
			branch = params.branch,
			title = params.title or "Shared session",
			org_role = "none",
			local_terminal_opt_in = false,
			local_write_opt_in = false,
			owner_only_approvals = true,
			frozen = false,
			acl_version = 1,
			role = "owner",
			members = {},
		}
	if org_role then
		s.org_role = org_role
	end
	if type(params.members) == "table" then
		local next_members: { multiplayer.ShareMember } = {}
		for _, entry in params.members do
			local uid = if type(entry) == "table" then tostring(entry.user_id or entry.userId or "") else ""
			if uid ~= "" then
				local role = if tostring(entry.role) == "driver" then "driver" else "viewer"
				table.insert(next_members, { user_id = uid, role = role :: multiplayer.MemberRole, invited_by = my_user_id() })
			end
		end
		s.members = next_members
	end
	if params.local_write_opt_in ~= nil then
		s.local_write_opt_in = params.local_write_opt_in == true
	end
	if params.local_terminal_opt_in ~= nil then
		s.local_terminal_opt_in = params.local_terminal_opt_in == true
	end
	if params.owner_only_approvals ~= nil then
		s.owner_only_approvals = params.owner_only_approvals == true
	end
	if params.frozen ~= nil then
		s.frozen = params.frozen == true
	end
	s.acl_version = (s.acl_version or 0) + 1
	upsert_share(s)
	return settled({ share = clone_share(s) })
end

mp.unshare = function(chat_id: string): any
	log(`multiplayer.unshare:{chat_id}`)
	local map = table.clone(shares_map:peek())
	map[chat_id] = nil
	local order: { string } = {}
	for _, id in share_order:peek() do
		if id ~= chat_id then
			table.insert(order, id)
		end
	end
	shares_map:set(map)
	share_order:set(order)
	sync()
	return settled({ ok = true })
end

mp.add_member = function(chat_id: string, user_id: string, role: multiplayer.MemberRole): any
	log(`multiplayer.add_member:{chat_id}:{user_id}:{role}`)
	local prev = shares_map:peek()[chat_id]
	if not prev then
		return settled(nil, "not_found")
	end
	local denied = check_policy(prev.host_kind, nil, role == "driver")
	if denied then
		return settled(nil, denied)
	end
	local s: multiplayer.ShareSummary = clone_share(prev)
	local replaced = false
	for i, m in s.members do
		if m.user_id == user_id then
			s.members[i] = { user_id = user_id, role = role, invited_by = my_user_id() }
			replaced = true
			break
		end
	end
	if not replaced then
		table.insert(s.members, { user_id = user_id, role = role, invited_by = my_user_id() })
	end
	s.acl_version = (s.acl_version or 0) + 1
	upsert_share(s)
	return settled({ share = clone_share(s) })
end

mp.remove_member = function(chat_id: string, user_id: string): any
	log(`multiplayer.remove_member:{chat_id}:{user_id}`)
	local prev = shares_map:peek()[chat_id]
	if not prev then
		return settled(nil, "not_found")
	end
	local s = clone_share(prev)
	local kept: { multiplayer.ShareMember } = {}
	for _, m in s.members do
		if m.user_id ~= user_id then
			table.insert(kept, m)
		end
	end
	s.members = kept
	s.acl_version = (s.acl_version or 0) + 1
	upsert_share(s)
	return settled({ share = clone_share(s) })
end

mp.set_presence = function(chat_id: string, state: multiplayer.PresenceState): any
	log(`multiplayer.set_presence:{chat_id}:{state}`)
	local all = table.clone(presence_map:peek())
	local list = table.clone(all[chat_id] or {})
	local uid = my_user_id()
	local filtered: { multiplayer.PresenceMember } = {}
	for _, entry in list do
		if entry.user_id ~= uid then
			table.insert(filtered, entry)
		end
	end
	if state ~= "left" then
		table.insert(filtered, { user_id = uid, state = state, updated_at = os.time() })
	end
	all[chat_id] = filtered
	presence_map:set(all)
	sync()
	return settled({ ok = true })
end

mp.post_comment = function(chat_id: string, body: string, opts: { reply_to_message_id: string?, mentions: { string }? }?): any
	local mentions = if opts and opts.mentions then opts.mentions else {}
	log(`multiplayer.post_comment:{chat_id}:{table.concat(mentions, ",")}:{body}`)
	next_seq += 1
	local comment: multiplayer.ChatComment = {
		seq = next_seq,
		id = `note_{next_seq}`,
		chat_id = chat_id,
		author_user_id = my_user_id(),
		body = body,
		reply_to_message_id = if opts then opts.reply_to_message_id else nil,
		mentions = table.clone(mentions),
		created_at = os.time(),
		edited_at = nil,
		deleted_at = nil,
	}
	local all = table.clone(comments_map:peek())
	local list = table.clone(all[chat_id] or {})
	table.insert(list, comment)
	all[chat_id] = list
	comments_map:set(all)
	sync()
	return settled({ comment = comment })
end

mp.edit_comment = function(chat_id: string, comment_id: string, body: string): any
	log(`multiplayer.edit_comment:{chat_id}:{comment_id}:{body}`)
	local all = table.clone(comments_map:peek())
	local list = table.clone(all[chat_id] or {})
	local updated: multiplayer.ChatComment? = nil
	for i, c in list do
		if c.id == comment_id then
			if c.author_user_id ~= my_user_id() then
				return settled(nil, "forbidden")
			end
			local copy = table.clone(c)
			copy.body = body
			copy.edited_at = os.time()
			list[i] = copy
			updated = copy
			break
		end
	end
	if not updated then
		return settled(nil, "not_found")
	end
	all[chat_id] = list
	comments_map:set(all)
	sync()
	return settled({ comment = updated })
end

mp.delete_comment = function(chat_id: string, comment_id: string): any
	log(`multiplayer.delete_comment:{chat_id}:{comment_id}`)
	local all = table.clone(comments_map:peek())
	local list = table.clone(all[chat_id] or {})
	local deleted: multiplayer.ChatComment? = nil
	for i, c in list do
		if c.id == comment_id then
			if c.author_user_id ~= my_user_id() then
				return settled(nil, "forbidden")
			end
			local copy = table.clone(c)
			copy.deleted_at = os.time()
			list[i] = copy
			deleted = copy
			break
		end
	end
	if not deleted then
		return settled(nil, "not_found")
	end
	all[chat_id] = list
	comments_map:set(all)
	sync()
	return settled({ comment = deleted })
end

local function reset_all()
	calls:set({})
	shares_map:set({})
	share_order:set({})
	presence_map:set({})
	comments_map:set({})
	sync()
end

ui.command {
	id = "multiplayer_stub.reset",
	title = "Reset multiplayer stub state",
	run = reset_all,
}

ui.command {
	id = "multiplayer_stub.seed_default",
	title = "Seed multiplayer M2 sessions, presence, and notes",
	run = function()
		reset_all()
		local s1: multiplayer.ShareSummary = {
			chat_id = "sh_org_cloud_driver",
			org_id = "org_1",
			owner_user_id = "user_grace",
			host_device_id = "cloud-org-1",
			host_kind = "org_cloud",
			space_id = "atlas",
			branch = "feat/multiplayer",
			title = "Org auth refactor",
			org_role = "driver",
			local_terminal_opt_in = false,
			local_write_opt_in = false,
			owner_only_approvals = true,
			frozen = false,
			acl_version = 2,
			role = "driver",
			members = {},
		}
		local s2: multiplayer.ShareSummary = {
			chat_id = "sh_direct_viewer",
			org_id = "org_1",
			owner_user_id = "user_alan",
			host_device_id = "cloud-personal-1",
			host_kind = "personal_cloud",
			space_id = "borealis",
			branch = "main",
			title = "Billing webhook audit",
			org_role = "none",
			local_terminal_opt_in = false,
			local_write_opt_in = false,
			owner_only_approvals = true,
			frozen = false,
			acl_version = 1,
			role = "viewer",
			members = {
				{ user_id = "user_ada", role = "viewer", invited_by = "user_alan" },
			},
		}
		local s3: multiplayer.ShareSummary = {
			chat_id = "sh_frozen_local",
			org_id = "org_1",
			owner_user_id = "user_grace",
			host_device_id = "grace-mbp",
			host_kind = "local",
			space_id = "atlas",
			branch = "hotfix/lock",
			title = "Frozen prod trace",
			org_role = "viewer",
			local_terminal_opt_in = false,
			local_write_opt_in = false,
			owner_only_approvals = true,
			frozen = true,
			acl_version = 4,
			role = "driver",
			members = {},
		}
		shares_map:set({
			sh_org_cloud_driver = s1,
			sh_direct_viewer = s2,
			sh_frozen_local = s3,
		})
		share_order:set({ "sh_org_cloud_driver", "sh_direct_viewer", "sh_frozen_local" })
		presence_map:set({
			sh_org_cloud_driver = {
				{ user_id = "user_grace", state = "typing", role = "owner", updated_at = os.time() },
				{ user_id = "user_alan", state = "viewing", role = "viewer", updated_at = os.time() },
			},
			sh_direct_viewer = {
				{ user_id = "user_alan", state = "viewing", role = "owner", updated_at = os.time() },
			},
		})
		comments_map:set({
			sh_org_cloud_driver = {
				{
					seq = 1,
					id = "note_grace_1",
					chat_id = "sh_org_cloud_driver",
					author_user_id = "user_grace",
					body = "Please check token expiry handling",
					mentions = { "user_ada" },
					created_at = os.time() - 120,
					edited_at = nil,
					deleted_at = nil,
				},
			},
		})
		sync()
	end,
}

ui.command {
	id = "multiplayer_stub.seed_owned_local_share",
	title = "Seed a1 as a local shared session owned by Ada",
	run = function()
		local s: multiplayer.ShareSummary = {
			chat_id = "a1",
			org_id = "org_1",
			owner_user_id = "user_ada",
			host_device_id = "mac",
			host_kind = "local",
			space_id = "atlas",
			branch = "fix/build",
			title = "Fix the build",
			org_role = "none",
			local_terminal_opt_in = false,
			local_write_opt_in = false,
			owner_only_approvals = true,
			frozen = false,
			acl_version = 1,
			role = "owner",
			members = {},
		}
		upsert_share(s)
	end,
}

ui.command {
	id = "multiplayer_stub.policy_restrict_all",
	title = "Disable whole-org sharing and local-host drivers in stub policies",
	run = function()
		local p = table.clone((settings_store.policies:peek() or {}) :: any)
		p.allowWholeOrgShare = false
		p.allowLocalHostDrivers = false
		settings_store.policies:set(p)
	end,
}

ui.command {
	id = "multiplayer_stub.policy_allow_org_no_local_drivers",
	title = "Allow org sharing while disabling local-host drivers",
	run = function()
		local p = table.clone((settings_store.policies:peek() or {}) :: any)
		p.allowWholeOrgShare = true
		p.allowLocalHostDrivers = false
		settings_store.policies:set(p)
	end,
}

return M
