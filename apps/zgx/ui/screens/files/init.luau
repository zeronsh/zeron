-- The session page's files: its folder's tree beside the file open, one band across both (ds.FilesPane, the gallery's Files page), on the session's device.

local ds = require("@ds")
local control = require("@ds/control")
local token = require("@ds/token")
local FilesPane = require("@ds/files_pane")
local Workspace = require("@app/screens/files/workspace")
local comments = require("@app/screens/files/comments")
local prefs = require("@app/screens/settings/prefs")
local api = require("@app/screens/files/api")
local paths = require("@app/screens/files/paths")

type Workspace = Workspace.Workspace
type View = Workspace.View

local menus: any = nil
do
	local ok, found = pcall(function()
		return (require :: any)("@app/screens/plugins/menus")
	end)
	if ok then
		menus = found
	end
end

export type Props = {
	project: any?,
	session: any?,
	radius: string?,
	view: string?,
	on_open_in_new_tab: ((path: string) -> ())?,
	initial: string?,
	open_elsewhere: ((path: string) -> boolean)?,
	on_add_to_chat: ((paths: { string }, root: string?) -> ())?,
	escape_hint: string?,
	[any]: any,
}

local M = {}

local function add_to_chat_fn(): ((paths: { string }, root: string?) -> ())?
	local ok, shared = pcall(function(): any
		return (require :: any)("@app/screens/chat/shared")
	end)
	if ok and shared and type(shared.add_to_chat) == "function" then
		return shared.add_to_chat
	end
	return nil
end
local add_to_chat = add_to_chat_fn()

-- The chat's links, if they are there (a fixture or a template may not have
-- them): its context and its opener (screens/chat/links).
local function chat_links(): (any, any)
	local ok, context, open = pcall(function(): (any, any)
		return (require :: any)("@app/screens/chat/links/context"), (require :: any)("@app/screens/chat/links/open")
	end)
	if ok and context and open then
		return context, open
	end
	return nil, nil
end

local LIMIT = 8 * 1024 * 1024

local tree_shown = ui.persist("files_tree", true)

type Where = { key: string, target: api.Target, name: string }

local function where_of(project: any, session: any): Where?
	local target = paths.target_of(project, session)
	if not target then
		return nil
	end
	local pv: any = control.value(project)
	local root = target.root
	local name: string = (if type(pv) == "table" then pv.name :: string? else nil)
		or (if root then string.match(root, "[^/]+$") else nil)
		or ui.t("files.name_fallback"):get()
	local key = `{target.device or "here"}:{root or target.chat or target.space}`
	return { key = key, target = target, name = name }
end

local DeleteQuestion = ui.component(function(props: { w: Workspace }): Node
	local w = props.w
	local asking = ui.use_state(false)
	ui.effect(function()
		asking:set(w.confirm:get() ~= nil)
	end)
	ui.effect(function()
		if not asking:get() and w.confirm:peek() ~= nil then
			w.confirm:set(nil)
		end
	end)
	return ui.div {
		hook = false,
		ds.Dialog {
			open = asking,
			title = ui.t("files.delete.title") :: any,
			tone = "danger",
			confirm = {
				label = ui.t("common.delete") :: any,
				on_click = function()
					Workspace.confirm_delete(w)
				end,
			},
			ui.text {
				function(): string
					local paths = w.confirm:get() or {}
					if #paths == 1 then
						return ui.t("files.delete.one", { name = Workspace.base_name(paths[1]) }):get()
					end
					return ui.t("files.delete.many", { n = #paths }):get()
				end,
				literal = true,
				wrap = true,
				text_size = "$font.size.md",
				color = "$text.secondary",
			},
		},
	}
end)

local function notice(w: Workspace): Node
	local function title(): string
		local p = w.problem:get()
		if not p then
			return ""
		end
		local args: { [string]: any } = { name = p.name or "" }
		if p.what == "files.workspace.not_revealed" then
			args.platform = ds.Locale.platform()
		end
		return ui.t(p.what, args):get()
	end
	local function body(): string
		local p = w.problem:get()
		if not p then
			return ""
		end
		return if p.why_key then ui.t(p.why_key):get() else p.why or ""
	end
	local function dismiss()
		w.problem:set(nil)
	end
	return ui.column {
		hook = "files.notice",
		w_full = true,
		shrink = 0,
		ui.show(function(): boolean
			local p = w.problem:get()
			return p ~= nil and p.retry == true
		end, ds.Banner {
			edge = true,
			tone = "warning",
			title = title,
			body = body,
			on_dismiss = dismiss,
			actions = {
				{
					label = ui.t("common.try_again"),
					primary = true,
					on_click = function()
						local retry = w.retry
						w.problem:set(nil)
						if retry then
							retry()
						end
					end,
				},
			},
		}),
		ui.show(function(): boolean
			local p = w.problem:get()
			return p ~= nil and p.retry ~= true
		end, ds.Banner { edge = true, tone = "warning", title = title, body = body, on_dismiss = dismiss }),
	}
end

local function folder(w: Workspace, v: View, props: Props, here: () -> Where?): Node
	-- Where this pane's own session is (`here` is shadowed below): the
	-- workspace is the folder's, shared by every pane on it, and its target
	-- is whichever pane was built last.
	local where = here
	local draft = ui.state(`files_comment:{v.id}`, nil :: { path: string, line: number, editing: string? }?)
	local draft_text = ui.state(`files_comment_text:{v.id}`, "")
	-- Narrow with a file open, the tree out over it: kept by the view.
	local tree_over = ui.state(`files_tree_over:{v.id}`, false)
	local reveal_line = ui.state(`files_reveal:{v.id}`, nil :: any)
	ui.effect(function()
		local want = Workspace.lines:get()[v.id]
		local d = v.doc:get()
		if want and d and d.path == want.path and d.state == "ready" then
			ui.batch(function()
				Workspace.lines:set_key(v.id, nil)
				reveal_line:set(want.at)
			end)
		end
	end)
	-- A folder asked for (a link to one, Panel.reveal_dir): placed in the
	-- tree and shown there. The tree is brought out if it was put away
	-- (`tree_shown`, Files' one choice for every pane: it stays on), and,
	-- in a pane too narrow for a file beside it, over the file.
	ui.effect(function()
		local want = Workspace.dirs:get()[v.id]
		if want then
			ui.batch(function()
				Workspace.dirs:set_key(v.id, nil)
				Workspace.place_dir(w, want)
				tree_shown:set(true)
				if FilesPane.narrow(w.pane_room:peek()) then
					tree_over:set(true)
				end
				v.reveal:set(want)
			end)
		end
	end)
	-- A name to find (a link to a file nothing found, Panel.find_in_files): the
	-- tree's filter set to it, the tree brought out as a folder's reveal does.
	ui.effect(function()
		local want = Workspace.filters:get()[v.id]
		if want then
			ui.batch(function()
				Workspace.filters:set_key(v.id, nil)
				w.filter:set(want)
				tree_shown:set(true)
				if FilesPane.narrow(w.pane_room:peek()) then
					tree_over:set(true)
				end
			end)
		end
	end)
	ui.effect(function()
		local now = here()
		if now and now.key == w.key then
			w.target = now.target
		end
	end)
	ui.on_cleanup(Workspace.watch(w))
	ui.after(0, function()
		if not w.listed then
			Workspace.load(w, "")
		end
	end)
	ui.effect(function()
		Workspace.drain(w, api.events:get())
	end)
	ui.effect(function()
		api.git:get()
		Workspace.apply_git(w)
	end)
	if props.initial and v.active:peek() == nil and v.doc:peek() == nil then
		v.active:set(props.initial)
	end
	local d = v.doc:peek()
	local last: string? = if d and w.meta[d.path] then d.path else nil
	ui.effect(function()
		local a = v.active:get()
		if a == last then
			return
		end
		if a and props.open_elsewhere and props.open_elsewhere(a) then
			v.active:set(last)
			return
		end
		if last and a and props.on_open_in_new_tab and v.dirty:peek() then
			v.active:set(last)
			props.on_open_in_new_tab(a)
			return
		end
		last = a
		Workspace.open(v, a)
	end)
	local query = ui.debounced(w.filter, 160)
	local found = ui.resource(function(): any
		local q = query:get()
		if #q < 2 or string.find(q, "/", 1, true) then
			return nil
		end
		return api.search(w.target, q):await()
	end)
	ui.effect(function()
		local list = found.data:get()
		if list then
			Workspace.place_found(w, list)
		end
	end)

	local radius = props.radius
	local function here(): boolean
		return w.here:get()
	end
	local function session_id(): string?
		return w.target.chat
	end
	local function more_menu(path: string, kind: string): { any }
		if not menus then
			return {}
		end
		return menus.entries("file", { path = path, kind = kind, session = session_id() })
	end
	local function reveal(path: string)
		Workspace.reveal(w, path)
	end
	local function open_external(path: string)
		Workspace.open_external(w, path)
	end
	-- What a link in the document at `document` is resolved against (the chat
	-- this pane is of, the document's folder): built again only when what it
	-- holds changes, so it is one table while it doesn't. Nil without a chat
	-- or a folder to resolve against.
	local link_ctx: any = nil
	local function link_context(document: string): any
		-- (This pane's session, not the workspace's target: another chat's
		-- pane on the same folder may have been built since.)
		local mine = where()
		local t = if mine and mine.key == w.key then mine.target else w.target
		local context = chat_links()
		if not context or not t.chat or not t.root then
			return nil
		end
		local dir = Workspace.parent_of(document)
		local now = context.build({ id = t.chat, cwd = t.root, device = t.device }, {
			doc = "preview",
			base_dir = if dir == "" then t.root else `{t.root}/{dir}`,
		})
		if not context.same(link_ctx, now) then
			link_ctx = now
		end
		return link_ctx
	end
	local pane = FilesPane {
		id = "files-pane",
		hook = "files.pane",
		shown = tree_shown,
		over = tree_over,
		room = w.pane_room,
		head = "line",
		w_full = true,
		grow = 1,
		min_h = 0,
		rounded = radius,
		theme = if radius then { zeron = { icon_button = { radius = control.nest(radius, 1, 6) } } } else nil,
		tree = {
			model = w.model,
			active = v.active,
			reveal = v.reveal,
			offset = w.offset,
			folds = w.folds,
			filter = w.filter,
			revision = w.revision,
			trash = false,
			hooks = { tools = "files.tree.tools" },
			loading = function(): boolean
				w.revision:get()
				return w.status:get() == "loading" or not w.listed
			end,
			on_expand = function(path: string)
				Workspace.load(w, path)
			end,
			on_rename = function(from: string, to: string): string?
				return Workspace.rename(w, from, to)
			end,
			on_move = function(paths: { string }, into: string): string?
				return Workspace.move(w, paths, into)
			end,
			on_create = function(path: string, dir: boolean): string?
				return Workspace.create(w, path, dir)
			end,
			on_delete = function(paths: { string }, confirmed: boolean): string?
				return Workspace.delete(w, paths, confirmed)
			end,
			on_reveal = reveal,
			openable = here,
			more_menu = more_menu :: any,
			on_open_new = props.on_open_in_new_tab,
			on_add_to_chat = props.on_add_to_chat or add_to_chat,
		},
		viewer = {
			id = "file-viewer",
			provide = {
				file = ui.computed(function(): string?
					local d = v.doc:get()
					return if d then token.file(d.path) else nil
				end),
			},
			doc = v.doc,
			drafts = w.drafts,
			places = w.places,
			root = w.name,
			limit = LIMIT,
			hooks = { actions = "files.header.actions" },
			on_save = function(path: string, text: string)
				Workspace.save(v, path, text)
			end,
			wrap_default = function(): boolean
				return prefs.word_wrap:get()
			end,
			autosave = function(): number?
				return if prefs.autosave:get() then prefs.autosave_delay:get() else nil
			end,
			blocks = function(): { any }
				local d = v.doc:get()
				if not d then
					return {}
				end
				local out: { any } = {}
				local writing = draft:get()
				for _, c in comments.of(w.target.root, d.path) do
					if not (writing and writing.editing == c.id) then
						table.insert(out, { key = c.id, line = c.line, kind = "comment", body = c.body })
					end
				end
				if writing and writing.path == d.path then
					table.insert(out, { key = "draft", line = writing.line, kind = "draft" })
				end
				return out
			end,
			block_view = function(b: any, c: any): Node
				local d = v.doc:peek()
				local path = if d then d.path else ""
				if b.kind == "draft" then
					return ds.InlineComposer {
						inset = c.inset,
						joined = c.joined,
						reveal = c.reveal,
						location = `{path}:{b.line}`,
						value = draft_text,
						placeholder = ui.t("files.comment.placeholder") :: any,
						submit = ui.t("files.comment.submit") :: any,
						on_cancel = function()
							draft:set(nil)
							draft_text:set("")
						end,
						on_submit = function(text: string)
							local body = string.match(text, "^%s*(.-)%s*$") or ""
							local writing = draft:peek()
							if body ~= "" and writing then
								if writing.editing then
									comments.edit(writing.editing, body)
								else
									comments.add({ path = writing.path, line = writing.line, body = body, root = w.target.root })
								end
							end
							draft:set(nil)
							draft_text:set("")
						end,
					}
				end
				return ds.InlineBlock {
					inset = c.inset,
					joined = c.joined,
					ds.CommentCard {
						-- zgx-lint: allow(untracked-get)
						author = { id = "me", name = ui.t("files.comment.you"):get() },
						body = b.body,
						mine = true,
						compact = true,
						on_edit = function()
							draft_text:set(b.body)
							draft:set({ path = path, line = b.line, editing = b.key })
						end,
						on_delete = function()
							comments.remove(b.key)
						end,
					},
				}
			end,
			on_add_block = if comments.available()
				then function(line: number)
					local d = v.doc:peek()
					if d then
						draft_text:set("")
						draft:set({ path = d.path, line = line })
					end
				end
				else nil,
			on_block_moved = function(key: string, line: number)
				local writing = draft:peek()
				if key == "draft" and writing then
					local moved = table.clone(writing)
					moved.line = line
					draft:set(moved)
				else
					comments.move(key, line)
				end
			end,
			-- A Markdown preview's pictures (the folder's files) and its links:
			-- the chat's pipeline opens them, against the document's folder
			-- (a link names a file, at a line, or a folder: shown in the tree);
			-- a pane with no chat of its own opens the folder's files alone.
			picture = function(path: string, src: string): string?
				return Workspace.picture(w, path, src)
			end,
			on_link = function(path: string, target: string, source: any)
				if Workspace.in_document(target) then
					-- (A place in the document itself: nothing to open.)
					return
				end
				local ctx = link_context(path)
				local _, open = chat_links()
				if ctx and open then
					(open.open :: any)(target, ctx, nil, if source == "code" then "code" else nil)
					return
				end
				local to = Workspace.relative(path, target)
				if not to or to == path then
					return
				end
				local id = w.model.by_path[to]
				if id and w.model.nodes[id].dir then
					v.reveal:set(to)
				else
					v.active:set(to)
				end
			end,
			reveal_line = reveal_line,
			escape_hint = props.escape_hint,
			code_size = function(): number?
				local size = (prefs :: any).code_font_size
				return if size then size:get() else nil
			end,
			on_dirty = function(path: string, on: boolean)
				w.dirty[path] = if on then true else nil
				local open = v.doc:peek()
				if open and open.path == path and v.dirty:peek() ~= on then
					v.dirty:set(on)
				end
			end,
			on_crumb = function(dir: string)
				v.reveal:set(if dir == "" then nil else dir)
			end,
			on_retry = function(path: string)
				Workspace.open(v, path)
			end,
			on_discard = function(path: string)
				Workspace.discard(v, path)
			end,
			on_reveal = reveal,
			on_open_default = open_external,
			on_open_editor = open_external,
			openable = here,
			more_menu = more_menu :: any,
		},
	}
	return ui.column {
		w_full = true,
		h_full = true,
		min_h = 0,
		notice(w),
		ui.presence(function(): string
			local s = w.status:get()
			return if s == "offline" or s == "failed" then s else "pane"
		end, function(kind: string): Node
			if kind == "pane" then
				return pane
			end
			return ds.EmptyState {
				icon = "folder",
				size = "sm",
				fill = true,
				title = (if kind == "offline" then ui.t("files.unreachable.title") else ui.t("files.unreadable.title")) :: any,
				body = (if kind == "offline"
					then ui.t("files.unreachable.body")
					else ui.t("files.unreadable.body")) :: any,
				action = {
					label = ui.t("common.try_again") :: any,
					on_click = function()
						w.status:set("loading")
						Workspace.load(w, "")
					end,
				},
			}
		end, { w_full = true, grow = 1, min_h = 0 }),
		DeleteQuestion { w = w },
	}
end

local Folder = ui.component(function(props: Props): Node
	local project, session = props.project, props.session
	if project == nil and session == nil then
		local route = require("@app/screens/shell/route") :: any
		project, session = route.project, route.session
	end
	local here = ui.computed(function(): Where?
		return where_of(project, session)
	end)
	local function now(): Where?
		return here:get()
	end
	local box: { [any]: any } = {}
	for k, v in props do
		if k ~= "project" and k ~= "session" and k ~= "radius" and k ~= "children" and k ~= "view" and k ~= "on_open_in_new_tab" and k ~= "initial" and k ~= "open_elsewhere" and k ~= "on_add_to_chat" and k ~= "escape_hint" then
			box[k] = v
		end
	end
	if box.w == nil and box.w_full == nil then
		box.w_full = true
	end
	if box.h == nil and box.h_full == nil and box.grow == nil then
		box.h_full = true
	end
	box.min_h = box.min_h or 0
	box[#box + 1] = ui.presence(function(): string
		local w = here:get()
		return if w then w.key else ""
	end, function(key: string): Node
		local w = here:peek()
		if key == "" or not w then
			return ds.EmptyState {
				icon = "folder",
				size = "sm",
				fill = true,
				title = ui.t("files.none.title") :: any,
				body = ui.t("files.none.body") :: any,
			}
		end
		local ws = Workspace.get(w.key, w.target, w.name)
		local v = Workspace.view(ws, props.view or `pane:{w.key}`)
		local ok, built = pcall(folder, ws, v, props, now)
		if ok then
			return built
		end
		print(`zeron-zgx: the files pane didn't build: {built}`)
		return ds.EmptyState {
			icon = "danger-triangle",
			size = "sm",
			fill = true,
			title = ui.t("files.broken.title") :: any,
			body = ui.t("files.broken.body") :: any,
		}
	end, { w_full = true, grow = 1, min_h = 0 })
	return ui.column(box)
end)

M.Pane = Folder

M.Tab = Folder

M.tab_file = Workspace.view_file
M.show_in_tab = Workspace.show_in_view
M.show_line = Workspace.show_line
-- Once its pane builds (or has), the tree of tab view `id` shows folder `path`.
M.show_dir = Workspace.show_dir
M.show_filter = Workspace.show_filter

function M.close_tab(id: string)
	Workspace.release(id)
end

return M
