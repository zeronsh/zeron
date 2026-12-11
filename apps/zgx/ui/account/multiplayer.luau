--!strict

local auth = require("@account/auth")

export type HostKind = "local" | "personal_cloud" | "org_cloud"
export type OrgRole = "none" | "viewer" | "driver"
export type ShareRole = "owner" | "driver" | "viewer"
export type MemberRole = "viewer" | "driver"
export type PresenceState = "viewing" | "typing" | "commenting" | "left"

export type ShareMember = {
	user_id: string,
	role: MemberRole,
	invited_by: string?,
	created_at: any?,
}

export type ShareSummary = {
	chat_id: string,
	root_chat_id: string?,
	org_id: string,
	owner_user_id: string,
	host_device_id: string?,
	host_kind: HostKind,
	space_id: string?,
	repo_id: string?,
	github_repo: string?,
	branch: string?,
	title: string?,
	org_role: OrgRole,
	local_terminal_opt_in: boolean,
	local_write_opt_in: boolean,
	owner_only_approvals: boolean,
	frozen: boolean,
	acl_version: number,
	updated_at: any?,
	role: ShareRole,
	members: { ShareMember },
}

export type PresenceMember = {
	user_id: string,
	device_id: string?,
	state: PresenceState,
	role: string?,
	updated_at: any?,
}

export type ChatComment = {
	seq: number,
	id: string,
	chat_id: string,
	author_user_id: string,
	body: string,
	reply_to_message_id: string?,
	mentions: { string },
	created_at: any?,
	edited_at: any?,
	deleted_at: any?,
}

export type SharesFeed = {
	shares: { ShareSummary },
	state: string,
}

export type PresenceFeed = {
	chat_id: string?,
	members: { PresenceMember },
	state: string,
}

export type CommentsFeed = {
	chat_id: string?,
	comments: { ChatComment },
	state: string,
}

export type ResolvedMember = {
	user_id: string,
	name: string,
	email: string?,
	handle: string?,
	avatar: string?,
	role: string?,
	you: boolean?,
}

local M = {}

M.shares_now = ui.shared("multiplayer.shares", {
	shares = {} :: { ShareSummary },
	state = "idle",
} :: SharesFeed)

M.presence_now = ui.shared("multiplayer.presence", {
	chat_id = nil,
	members = {} :: { PresenceMember },
	state = "idle",
} :: PresenceFeed)

M.comments_now = ui.shared("multiplayer.comments", {
	chat_id = nil,
	comments = {} :: { ChatComment },
	state = "idle",
} :: CommentsFeed)

M.shares = ui.computed(function(): { ShareSummary }
	return M.shares_now:get().shares or {}
end)

M.state = ui.computed(function(): string
	return M.shares_now:get().state or "idle"
end)

M.presence = ui.computed(function(): { PresenceMember }
	return M.presence_now:get().members or {}
end)

M.presence_state = ui.computed(function(): string
	return M.presence_now:get().state or "idle"
end)

M.comments = ui.computed(function(): { ChatComment }
	return M.comments_now:get().comments or {}
end)

M.comments_state = ui.computed(function(): string
	return M.comments_now:get().state or "idle"
end)

local function find_share(list: { ShareSummary }?, chat_id: string?): ShareSummary?
	if not chat_id or chat_id == "" or not list then
		return nil
	end
	for _, share in list do
		if share.chat_id == chat_id then
			return share
		end
	end
	return nil
end

function M.share_for(chat_id: string?): ShareSummary?
	return find_share(M.shares:get(), chat_id)
end

function M.peek_share_for(chat_id: string?): ShareSummary?
	local feed = M.shares_now:peek()
	return find_share(if feed then feed.shares else nil, chat_id)
end

function M.role_for(chat_id: string?): ShareRole?
	local share = M.share_for(chat_id)
	if not share then
		return nil
	end
	return share.role
end

function M.is_read_only(chat_id: string?): boolean
	local share = M.share_for(chat_id)
	if not share then
		return false
	end
	return share.frozen == true or share.role == "viewer"
end

function M.presence_for(chat_id: string?): { PresenceMember }
	if not chat_id or chat_id == "" then
		return {}
	end
	local feed = M.presence_now:get()
	if feed.chat_id ~= chat_id then
		return {}
	end
	local active: { PresenceMember } = {}
	for _, entry in feed.members or {} do
		if entry.state ~= "left" then
			table.insert(active, entry)
		end
	end
	return active
end

local function is_deleted(comment: ChatComment): boolean
	return comment.deleted_at ~= nil and comment.deleted_at ~= "" and comment.deleted_at ~= false
end

function M.comments_for(chat_id: string?): { ChatComment }
	if not chat_id or chat_id == "" then
		return {}
	end
	local feed = M.comments_now:get()
	if feed.chat_id ~= chat_id then
		return {}
	end
	local visible: { ChatComment } = {}
	for _, comment in feed.comments or {} do
		if not is_deleted(comment) then
			table.insert(visible, comment)
		end
	end
	return visible
end

function M.member_user_id(member: any, you_user_id: string?): string?
	if not member then
		return nil
	end
	if type(member.user_id) == "string" and member.user_id ~= "" then
		return member.user_id
	end
	if type(member.userId) == "string" and member.userId ~= "" then
		return member.userId
	end
	if member.you == true and type(you_user_id) == "string" and you_user_id ~= "" then
		return you_user_id
	end
	if type(member.id) == "string" and member.id ~= "" then
		return member.id
	end
	return nil
end

function M.resolve_member(user_id: string?, members: { any }?, me_override: any?): ResolvedMember
	local uid = if type(user_id) == "string" and user_id ~= "" then user_id else "unknown"
	local auth_user: any = me_override or auth.user:get()
	local my_id = if auth_user and type(auth_user.id) == "string" then auth_user.id else nil
	if members then
		for _, member in members do
			local resolved_id = M.member_user_id(member, my_id)
			if resolved_id == uid or (member.you == true and my_id == uid) then
				local display = if type(member.name) == "string" and member.name ~= ""
					then member.name
					elseif type(member.username) == "string" and member.username ~= "" then member.username
					elseif type(member.email) == "string" and member.email ~= "" then member.email
					else uid
				return {
					user_id = uid,
					name = display,
					email = member.email,
					handle = member.username or member.handle,
					avatar = member.avatar,
					role = member.role,
					you = member.you == true or (my_id ~= nil and my_id == uid),
				}
			end
		end
	end
	if auth_user and my_id == uid then
		local display = if type(auth_user.name) == "string" and auth_user.name ~= ""
			then auth_user.name
			elseif type(auth_user.handle) == "string" and auth_user.handle ~= "" then auth_user.handle
			elseif type(auth_user.email) == "string" and auth_user.email ~= "" then auth_user.email
			else uid
		return {
			user_id = uid,
			name = display,
			email = auth_user.email,
			handle = auth_user.handle,
			avatar = auth_user.avatar,
			you = true,
		}
	end
	return {
		user_id = uid,
		name = uid,
	}
end

function M.get_share(chat_id: string): any
	return ui.call("multiplayer.get_share", { chat_id = chat_id })
end

function M.update_share(params: { [string]: any }): any
	return ui.call("multiplayer.update_share", params)
end

function M.unshare(chat_id: string): any
	return ui.call("multiplayer.unshare", { chat_id = chat_id })
end

function M.add_member(chat_id: string, user_id: string, role: MemberRole): any
	return ui.call("multiplayer.add_member", {
		chat_id = chat_id,
		user_id = user_id,
		role = role,
	})
end

function M.remove_member(chat_id: string, user_id: string): any
	return ui.call("multiplayer.remove_member", {
		chat_id = chat_id,
		user_id = user_id,
	})
end

function M.set_presence(chat_id: string, state: PresenceState): any
	return ui.call("multiplayer.set_presence", {
		chat_id = chat_id,
		state = state,
	})
end

function M.post_comment(chat_id: string, body: string, opts: { reply_to_message_id: string?, mentions: { string }? }?): any
	local payload: { [string]: any } = {
		chat_id = chat_id,
		body = body,
	}
	if opts then
		if opts.reply_to_message_id and opts.reply_to_message_id ~= "" then
			payload.reply_to_message_id = opts.reply_to_message_id
		end
		if opts.mentions then
			payload.mentions = opts.mentions
		end
	end
	return ui.call("multiplayer.post_comment", payload)
end

function M.edit_comment(chat_id: string, comment_id: string, body: string): any
	return ui.call("multiplayer.edit_comment", {
		chat_id = chat_id,
		comment_id = comment_id,
		body = body,
	})
end

function M.delete_comment(chat_id: string, comment_id: string): any
	return ui.call("multiplayer.delete_comment", {
		chat_id = chat_id,
		comment_id = comment_id,
	})
end

return M
