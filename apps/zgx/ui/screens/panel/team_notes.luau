--!strict

local auth = require("@account/auth")
local multiplayer = require("@account/multiplayer")
local route = require("@app/screens/shell/route")
local settings_store = require("@app/screens/settings/store")
local ds = require("@ds")
local comment_ds = require("@ds/comment")
local locale = require("@ds/locale")

local M = {}

local function resolve_chat_id(props: { session: any }): string?
	local s = props.session
	if type(s) == "function" then
		local v = s()
		if type(v) == "string" and v ~= "" then
			return v
		elseif type(v) == "table" and type(v.id) == "string" and v.id ~= "" then
			return v.id
		end
	elseif type(s) == "string" and s ~= "" then
		return s
	elseif type(s) == "table" and type(s.id) == "string" and s.id ~= "" then
		return s.id
	end
	local rs = route.session:get()
	return if rs then rs.id else nil
end

local function parse_timestamp(raw: any): number?
	if type(raw) == "number" then
		return if raw > 1e12 then math.floor(raw / 1000) else math.floor(raw)
	end
	if type(raw) ~= "string" or raw == "" then
		return nil
	end
	local y, mo, d, h, mi, sec = string.match(raw, "^(%d%d%d%d)-(%d%d)-(%d%d)[T ](%d%d):(%d%d):(%d%d)")
	if not y then
		return nil
	end
	return os.time({
		year = tonumber(y) :: number,
		month = tonumber(mo) :: number,
		day = tonumber(d) :: number,
		hour = tonumber(h) :: number,
		min = tonumber(mi) :: number,
		sec = tonumber(sec) :: number,
	})
end

local function mention_token(member: any, my_id: string?): string
	if type(member.username) == "string" and member.username ~= "" then
		return member.username
	end
	if type(member.handle) == "string" and member.handle ~= "" then
		return member.handle
	end
	if type(member.email) == "string" and member.email ~= "" then
		local local_part = string.match(member.email, "^([^@]+)@")
		if local_part and local_part ~= "" then
			return local_part
		end
	end
	if type(member.name) == "string" and member.name ~= "" then
		local first = string.lower((string.gsub(member.name, "%s+", "")))
		if first ~= "" then
			return first
		end
	end
	return multiplayer.member_user_id(member, my_id) or "member"
end

local function trim(text: string): string
	return string.match(text, "^%s*(.-)%s*$") or ""
end

local function collect_mentions(body: string, picked: { string }, members: { any }, my_id: string?): { string }
	local seen: { [string]: boolean } = {}
	local out: { string } = {}
	for _, uid in picked do
		if uid ~= "" and not seen[uid] then
			seen[uid] = true
			table.insert(out, uid)
		end
	end
	for token in string.gmatch(body, "@([%w_%-%.]+)") do
		local q = string.lower(token)
		for _, m in members do
			local uid = multiplayer.member_user_id(m, my_id)
			if uid and not seen[uid] then
				local tok = string.lower(mention_token(m, my_id))
				local name_l = if type(m.name) == "string" then string.lower(m.name) else ""
				if tok == q or string.lower(uid) == q or (name_l ~= "" and string.find(name_l, q, 1, true) == 1) then
					seen[uid] = true
					table.insert(out, uid)
				end
			end
		end
	end
	return out
end

function M.Tab(props: { session: any, key: string?, tab: any? }): Node
	local draft = ui.use_state("")
	local edit_draft = ui.use_state("")
	local editing_id = ui.use_state(nil :: string?)
	local selected_mentions = ui.use_state({} :: { string })
	local picker_forced = ui.use_state(false)
	local busy = ui.use_state(false)
	local error_msg = ui.use_state(nil :: any)

	ui.effect(function()
		if auth.signed_in:get() and #settings_store.members:peek() == 0 then
			settings_store.load_members()
		end
	end)

	local chat_id = ui.computed(function(): string?
		return resolve_chat_id(props)
	end)

	local comments = ui.computed(function(): { multiplayer.ChatComment }
		return multiplayer.comments_for(chat_id:get())
	end)

	local mention_query = ui.computed(function(): string?
		local q = string.match(draft:get(), "@([%w_%-%.]*)$")
		return q
	end)

	local mention_candidates = ui.computed(function(): { any }
		local q = mention_query:get()
		local show = picker_forced:get() or q ~= nil
		if not show then
			return {}
		end
		local query = string.lower(q or "")
		local members = settings_store.members:get()
		local out: { any } = {}
		for _, m in members do
			if query == "" then
				table.insert(out, m)
			else
				local name_l = string.lower(tostring(m.name or ""))
				local handle_l = string.lower(tostring(m.username or m.handle or ""))
				local email_l = string.lower(tostring(m.email or ""))
				if string.find(name_l, query, 1, true)
					or string.find(handle_l, query, 1, true)
					or string.find(email_l, query, 1, true)
				then
					table.insert(out, m)
				end
			end
		end
		return out
	end)

	local last_commenting = ui.use_state(false)
	ui.effect(function()
		local id = chat_id:get()
		local typing = trim(draft:get()) ~= ""
		local is_shared = id ~= nil and multiplayer.share_for(id) ~= nil
		if is_shared and id and typing ~= last_commenting:peek() then
			last_commenting:set(typing)
			pcall(multiplayer.set_presence, id, if typing then "commenting" else "viewing")
		end
	end)

	local function insert_mention(member: any)
		local me: any = auth.user:peek()
		local my_id = if me and type(me.id) == "string" then me.id else nil
		local uid = multiplayer.member_user_id(member, my_id)
		local token = mention_token(member, my_id)
		local cur = draft:peek()
		local replaced, count = string.gsub(cur, "@([%w_%-%.]*)$", `@{token} `, 1)
		if count > 0 then
			draft:set(replaced)
		else
			local sep = if cur ~= "" and not string.match(cur, "%s$") then " " else ""
			draft:set(`{cur}{sep}@{token} `)
		end
		if uid and uid ~= "" then
			local next_mentions = table.clone(selected_mentions:peek())
			if not table.find(next_mentions, uid) then
				table.insert(next_mentions, uid)
				selected_mentions:set(next_mentions)
			end
		end
		picker_forced:set(false)
	end

	local function submit_note()
		local id = chat_id:peek()
		local body = trim(draft:peek())
		if not id or id == "" or body == "" or busy:peek() then
			return
		end
		local me: any = auth.user:peek()
		local my_id = if me and type(me.id) == "string" then me.id else nil
		local mentions = collect_mentions(body, selected_mentions:peek(), settings_store.members:peek(), my_id)
		busy:set(true)
		error_msg:set(nil)
		multiplayer
			.post_comment(id, body, { mentions = mentions })
			:after(function()
				busy:set(false)
				draft:set("")
				selected_mentions:set({})
				picker_forced:set(false)
			end, function()
				busy:set(false)
				error_msg:set(locale.t("multiplayer.error.generic"))
			end)
	end

	local function comment_row(comment: multiplayer.ChatComment): Node
		return ui.presence(function(): string
			return `{comment.id}:{tostring(editing_id:get() == comment.id)}:{tostring(comment.edited_at)}:{comment.body}`
		end, function(): Node
			local members = settings_store.members:get()
			local me: any = auth.user:get()
			local my_id = if me and type(me.id) == "string" then me.id else nil
			local author = multiplayer.resolve_member(comment.author_user_id, members, me)
			local mine = my_id ~= nil and comment.author_user_id == my_id
			local is_editing = editing_id:get() == comment.id
			local is_edited = comment.edited_at ~= nil and comment.edited_at ~= "" and comment.edited_at ~= false

			local edit_content: Node? = if is_editing
				then ui.column {
					w_full = true,
					gap = "$space.2",
					ui.div {
						id = `team-note-edit-input-{comment.id}`,
						w_full = true,
						ds.TextArea {
							value = edit_draft,
							label = locale.t("multiplayer.notes.edit_placeholder"),
							rows = 2,
							max_rows = 5,
							placeholder = locale.t("multiplayer.notes.edit_placeholder"),
						},
					},
					ui.row {
						gap = "$space.2",
						items = "center",
						ds.Button {
							id = `team-note-save-{comment.id}`,
							size = "xs",
							tone = "primary",
							on_click = function()
								local id = chat_id:peek()
								local body = trim(edit_draft:peek())
								if not id or body == "" or busy:peek() then
									return
								end
								busy:set(true)
								error_msg:set(nil)
								multiplayer
									.edit_comment(id, comment.id, body)
									:after(function()
										busy:set(false)
										editing_id:set(nil)
										edit_draft:set("")
									end, function()
										busy:set(false)
										error_msg:set(locale.t("multiplayer.error.generic"))
									end)
							end,
							locale.t("multiplayer.notes.save"),
						},
						ds.Button {
							id = `team-note-cancel-{comment.id}`,
							size = "xs",
							tone = "ghost",
							on_click = function()
								editing_id:set(nil)
								edit_draft:set("")
							end,
							locale.t("multiplayer.notes.cancel"),
						},
					},
				}
				else nil

			local actions: { comment_ds.Action }? = if mine
				then {
					{
						id = `team-note-edit-{comment.id}`,
						icon = "pen",
						label = locale.t("multiplayer.notes.edit"),
						on_click = function()
							editing_id:set(comment.id)
							edit_draft:set(comment.body)
						end,
					},
					{
						id = `team-note-delete-{comment.id}`,
						icon = "trash-bin-minimalistic",
						label = locale.t("multiplayer.notes.delete"),
						danger = true,
						on_click = function()
							local id = chat_id:peek()
							if not id or busy:peek() then
								return
							end
							busy:set(true)
							error_msg:set(nil)
							multiplayer
								.delete_comment(id, comment.id)
								:after(function()
									busy:set(false)
									if editing_id:peek() == comment.id then
										editing_id:set(nil)
									end
								end, function()
									busy:set(false)
									error_msg:set(locale.t("multiplayer.error.generic"))
								end)
						end,
					},
				}
				else nil

			return ui.div {
				id = `team-note-{comment.id}`,
				w_full = true,
				ds.CommentCard {
					author = {
						id = author.user_id,
						name = author.name,
						src = author.avatar,
					},
					at = parse_timestamp(comment.created_at),
					body = comment.body,
					mine = mine,
					edited = is_edited,
					actions = actions :: any,
					content = edit_content,
				},
			}
		end)
	end

	return ui.column {
		id = "team-notes-panel",
		w_full = true,
		h_full = true,
		min_h = 0,
		gap = "$space.2",
		p = "$space.3",
		ui.div {
			id = "team-notes-agent-notice",
			w_full = true,
			shrink = 0,
			ds.Banner {
				tone = "info",
				icon = "eye-closed",
				title = locale.t("multiplayer.notes.private_notice"),
			},
		},
		ui.scroll {
			id = "team-notes-stream",
			grow = 1,
			w_full = true,
			min_h = 0,
			overscroll = "contain",
			ui.column {
				w_full = true,
				gap = "$space.2",
				ui.each(comments, comment_row, {
					key = function(c: multiplayer.ChatComment): string
						return `{c.id}:{c.seq}:{tostring(c.edited_at)}:{c.body}`
					end,
				}),
				ui.show(function(): boolean
					return #comments:get() == 0
				end, ui.div {
					id = "team-notes-empty",
					w_full = true,
					py = "$space.6",
					ds.EmptyState {
						icon = "chat-round-line",
						size = "sm",
						title = locale.t("multiplayer.notes.empty_title") :: any,
						body = locale.t("multiplayer.notes.empty_body") :: any,
					},
				}),
			},
		},
		ui.show(function(): boolean
			return #mention_candidates:get() > 0
		end, ui.column {
			id = "team-notes-mention-picker",
			w_full = true,
			shrink = 0,
			p = "$space.1",
			rounded = "$radius.md",
			bg = "$surface.raised",
			border = "$border.subtle",
			gap = "$space.1",
			ui.each(mention_candidates, function(member: any): Node
				local me: any = auth.user:peek()
				local my_id = if me and type(me.id) == "string" then me.id else nil
				local uid = multiplayer.member_user_id(member, my_id) or ""
				local who = multiplayer.resolve_member(uid, settings_store.members:get(), me)
				return ui.button {
					id = `team-note-mention-{uid}`,
					w_full = true,
					px = "$space.2",
					py = "$space.1",
					rounded = "$radius.sm",
					cursor = "pointer",
					label = who.name,
					on_click = function()
						insert_mention(member)
					end,
					ds.Person {
						id = who.user_id,
						name = who.name,
						src = who.avatar,
						detail = `@{mention_token(member, my_id)}`,
						size = 20,
					},
				}
			end, {
				key = function(member: any): string
					return multiplayer.member_user_id(member) or tostring(member.name or "")
				end,
			}),
		}),
		ui.div {
			h = 1,
			w_full = true,
			shrink = 0,
			bg = "$border.subtle",
		},
		ui.column {
			w_full = true,
			shrink = 0,
			gap = "$space.2",
			pt = "$space.2",
			ui.div {
				id = "team-notes-input-wrap",
				w_full = true,
				ds.TextArea {
					value = draft,
					label = locale.t("multiplayer.notes.input_label"),
					placeholder = locale.t("multiplayer.notes.placeholder"),
					rows = 2,
					max_rows = 5,
					on_submit = function()
						submit_note()
					end,
				},
			},
			ui.show(function(): boolean
				return error_msg:get() ~= nil
			end, ui.text {
				function(): any
					return error_msg:get() or ""
				end,
				text_size = "$font.size.xs",
				color = "$zeron.destructive.ink",
			}),
			ui.row {
				w_full = true,
				items = "center",
				gap = "$space.2",
				ds.Button {
					id = "team-notes-mention-btn",
					size = "xs",
					tone = "ghost",
					on_click = function()
						picker_forced:toggle()
					end,
					locale.t("multiplayer.notes.mention_btn"),
				},
				ui.div { grow = 1 },
				ds.Button {
					id = "team-notes-post-btn",
					size = "sm",
					tone = "primary",
					disabled = function(): boolean
						local id = chat_id:get()
						return busy:get() or not id or trim(draft:get()) == ""
					end,
					busy = busy,
					on_click = submit_note,
					locale.t("multiplayer.notes.post"),
				},
			},
		},
	}
end

return M
