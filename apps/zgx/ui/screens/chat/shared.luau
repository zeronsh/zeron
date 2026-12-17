-- What the chat page's parts share: the one composer's draft, what it carries and the passages quoted into it, each chat's own (as Zeron's composer keeps them, cr

local Quote = require("@ds/quote")
local Annotation = require("@ds/annotation")
local sessions = require("@account/sessions")
local agents = require("@account/agents")
local cloud = require("@account/cloud")
local locale = require("@ds/locale")
local toast = require("@ds/toast")
local ChatLinks = require("@app/screens/chat/chat_links")
-- Which of Zeron's built-in plugins run: the Control room's references
-- are Orchestrators' (its `ref`, ds/orch_ref), only while it's on.
local plugins = require("@account/plugins")
local function orch_ref(): any
	local orch = plugins.module("orchestrators")
	return if orch then orch.ref else nil
end
local route = require("@app/screens/shell/route")

local Draft = require("@ds/draft_text")
local ComposerAtoms = require("@ds/composer_atoms")
local AttachmentMentions = require("@ds/attachment_mentions")
local Carried = require("@app/screens/chat/carried")
local M = {}

M.text = ui.shared("chat.composer.text", "")
M.atoms = ui.shared("chat.composer.atoms", {} :: { ComposerAtoms.AtomEntry })
M.cargo = ui.shared("chat.composer.cargo", {} :: { any })
M.quotes = ui.shared("chat.composer.quotes", {} :: { [string]: string })
M.chosen = ui.shared("chat.composer.chosen", {} :: { [string]: boolean })
M.picks = ui.shared("chat.composer.picks", {} :: { [string]: { [string]: any } })
M.offset = ui.shared("chat.transcript.offset", 1e9)
M.shown = ui.shared("chat.transcript.session", nil :: string?)
M.anchor = ui.shared("chat.transcript.anchor", nil :: any)
local pill_widths: { [string]: State<number?> } = {}
function M.pill_width_of(kind: "jump" | "waiting", key: string): State<number?>
	local k = `{kind}|{key}`
	local s = pill_widths[k]
	if not s then
		s = ui.shared(`chat.pills.{k}`, nil :: number?)
		pill_widths[k] = s
	end
	return s :: State<number?>
end
local pill_owner: { [string]: any } = {}
function M.pill_teller(kind: "jump" | "waiting", key: string): (w: number?) -> ()
	local me = {}
	local s = M.pill_width_of(kind, key)
	local k = `{kind}|{key}`
	return function(w: number?)
		if w == nil and pill_owner[k] ~= me then
			return
		end
		pill_owner[k] = if w == nil then nil else me
		if s:peek() ~= w then
			s:set(w)
		end
	end
end
M.at_foot = ui.shared("chat.pills.at_foot", "page")
M.jump_width = M.pill_width_of("jump", "page")
M.pill_width = M.pill_width_of("waiting", "window")
M.places = ui.shared("chat.transcript.places", {} :: { [string]: any })
local KEPT_PLACES = 200
local saved_places = ui.persist("chat_places", {} :: { [string]: any })
do
	local saved = saved_places:peek()
	if next(M.places:peek()) == nil and type(saved) == "table" and next(saved) ~= nil then
		local all: { [string]: any } = {}
		for id, kept in saved do
			if type(kept) == "table" and type(kept.place) == "table" then
				all[id] = kept.place
			end
		end
		M.places:set(all)
	end
end
ui.effect(function()
	local places = M.places:get()
	local shown = M.shown:get()
	local reading = M.anchor:get()
	local before = saved_places:peek()
	local now = os.time()
	local all: { [string]: any } = {}
	local count = 0
	for id, place in places do
		if id ~= shown then
			local was = if type(before) == "table" then before[id] else nil
			local at = if type(was) == "table" and was.at and was.place and was.place.id == place.id and was.place.dy == place.dy then was.at else now
			all[id] = { place = place, at = at }
			count += 1
		end
	end
	if shown and reading ~= nil then
		all[shown] = { place = reading, at = now }
		count += 1
	end
	if count > KEPT_PLACES then
		local order: { { id: string, at: number } } = {}
		for id, kept in all do
			table.insert(order, { id = id, at = tonumber(kept.at) or 0 })
		end
		table.sort(order, function(a: { id: string, at: number }, b: { id: string, at: number }): boolean
			return a.at > b.at
		end)
		for i = KEPT_PLACES + 1, #order do
			all[order[i].id] = nil
		end
	end
	saved_places:set(all)
end)
local kept = ui.shared("chat.composer.drafts", {} :: { [string]: any })
local here = ui.shared("chat.composer.here", "")
M.focus = ui.state("chat_focus", 0)
M.dock_h = ui.state("chat_dock_h", 52)
M.dock_target = ui.state("chat_dock_target", 52)
local made = ui.shared("chat.composer.chips_made", 0)
local function chip_id(kind: string): string
	local n = made:peek() + 1
	made:set(n)
	return `{kind}{n}`
end

local saved_new = ui.persist("chat_new_draft", nil :: any)
do
	local all = kept:peek()
	local was = saved_new:peek()
	if type(was) == "table" and all[""] == nil and here:peek() == "" and M.text:peek() == "" and #M.cargo:peek() == 0 then
		ui.batch(function()
			M.text:set(if type(was.text) == "string" then was.text else "")
			M.atoms:set(if type(was.atoms) == "table" then ComposerAtoms.restyle(was.atoms) else {})
			M.cargo:set(if type(was.cargo) == "table" then was.cargo else {})
			M.quotes:set(if type(was.quotes) == "table" then was.quotes else {})
			local top = made:peek()
			for _, c in M.cargo:peek() do
				local n = tonumber(string.match(tostring(c.id or ""), "(%d+)$"))
				if n and n > top then
					top = n
				end
			end
			if top ~= made:peek() then
				made:set(top)
			end
		end)
	end
end
local SAVE_EVERY = 250
local saved_at = -math.huge
local function save_new()
	saved_at = ui.now()
	local now: any = nil
	if here:peek() == "" then
		local text, atoms, cargo, quotes = M.text:peek(), ComposerAtoms.live(M.atoms), M.cargo:peek(), M.quotes:peek()
		if text ~= "" or #cargo > 0 then
			now = { text = text, atoms = atoms, cargo = cargo, quotes = quotes }
		end
	else
		local put = kept:peek()[""]
		if put then
			now = { text = put.text, atoms = put.atoms, cargo = put.cargo, quotes = put.quotes }
		end
	end
	if now ~= nil or saved_new:peek() ~= nil then
		saved_new:set(now)
	end
end
ui.effect(function()
	if here:get() == "" then
		M.text:len()
		M.atoms:len()
		M.cargo:get()
		M.quotes:get()
	else
		kept:len()
	end
	local wait = SAVE_EVERY - (ui.now() - saved_at)
	if wait <= 0 then
		save_new()
	else
		ui.after(wait, save_new)
	end
end)
local closing = ui.shared("app.closing", false)
ui.effect(function()
	if closing:get() == true then
		save_new()
	end
end)

local FileLinks = require("@app/screens/chat/file_links")
M.file_link = FileLinks.link
M.file_of = FileLinks.path_of

local MAX_IMAGE_PREVIEW_BYTES = 24 * 1024 * 1024

local function is_image(name: string): boolean
	local ext = string.match(string.lower(name), "%.(%a+)$")
	return ext == "png" or ext == "jpg" or ext == "jpeg" or ext == "webp"
end

local function previewable_image(path: string?, size: number?): boolean
	if type(size) == "number" and size > MAX_IMAGE_PREVIEW_BYTES then
		return false
	end
	if type(path) == "string" and path ~= "" then
		local ok, can = pcall(ui.call_sync, "chat.image_previewable", path)
		if ok and can == false then
			return false
		end
	end
	return true
end

function M.showing(): string
	return here:peek()
end

function M.owner(): string
	return here:get()
end

M.showing_now = M.owner

function M.show(key: string)
	local was = here:peek()
	if was == key then
		return
	end
	ui.batch(function()
		local all = table.clone(kept:peek())
		local text, atoms, cargo, quotes, chosen = M.text:peek(), ComposerAtoms.live(M.atoms), M.cargo:peek(), M.quotes:peek(), M.chosen:peek()
		if text ~= "" or #cargo > 0 or next(chosen) ~= nil then
			all[was] = { text = text, atoms = atoms, cargo = cargo, quotes = quotes, chosen = chosen }
		else
			all[was] = nil
		end
		local now = all[key]
		all[key] = nil
		kept:set(all)
		here:set(key)
		ComposerAtoms.apply(
			M.text,
			M.atoms,
			if now then now.text else "",
			if now and type(now.atoms) == "table" then now.atoms else {}
		)
		M.cargo:set(if now then now.cargo else {})
		M.quotes:set(if now and now.quotes then now.quotes else {})
		M.chosen:set(if now and now.chosen then now.chosen else {})
	end)
end

function M.take(): (string, { any }, string, { ComposerAtoms.AtomEntry })
	local raw = M.text:peek()
	local atoms = ComposerAtoms.live(M.atoms)
	local encoded = ComposerAtoms.encode(raw, atoms)
	local text = Quote.expand(encoded, Quote.kept(encoded, M.quotes:peek()))
	local cargo = M.cargo:peek()
	ui.batch(function()
		M.text:set("")
		M.atoms:set({})
		M.cargo:set({})
		M.quotes:set({})
	end)
	if here:peek() == "" then
		save_new()
	end
	return text, cargo, raw, atoms
end

function M.lift(): { text: string, atoms: { ComposerAtoms.AtomEntry }, cargo: { any }, quotes: { [string]: string } }?
	local text, atoms, cargo, quotes = M.text:peek(), ComposerAtoms.live(M.atoms), M.cargo:peek(), M.quotes:peek()
	if text == "" and #cargo == 0 then
		return nil
	end
	ui.batch(function()
		M.text:set("")
		M.atoms:set({})
		M.cargo:set({})
		M.quotes:set({})
	end)
	return { text = text, atoms = atoms, cargo = cargo, quotes = quotes }
end

function M.lay(d: { text: string, atoms: { ComposerAtoms.AtomEntry }?, cargo: { any }, quotes: { [string]: string } })
	local here_text, here_atoms, here_cargo = M.text:peek(), ComposerAtoms.live(M.atoms), M.cargo:peek()
	ui.batch(function()
		if here_text == "" and #here_cargo == 0 then
			ComposerAtoms.apply(M.text, M.atoms, d.text, if type(d.atoms) == "table" then d.atoms else {})
			M.cargo:set(d.cargo)
			M.quotes:set(d.quotes)
			return
		end
		local quotes = table.clone(M.quotes:peek())
		for line, passage in d.quotes do
			quotes[line] = passage
		end
		M.quotes:set(quotes)
		if d.text ~= "" then
			local prefix_chars = if here_text == "" then 0 else ComposerAtoms.char_len(here_text .. "\n\n")
			local combined = table.clone(here_atoms)
			if type(d.atoms) == "table" and #d.atoms > 0 then
				for _, a in ComposerAtoms.shift(d.atoms, prefix_chars) do
					table.insert(combined, a)
				end
			end
			ComposerAtoms.apply(M.text, M.atoms, if here_text == "" then d.text else `{here_text}\n\n{d.text}`, combined)
		end
		for _, item in d.cargo do
			local moved = table.clone(item)
			moved.mention = nil
			M.push_cargo(nil, moved)
		end
	end)
	M.focus:add(1)
end

function M.mention(q: Quote.Quote)
	local line = Quote.line(q)
	local quotes = table.clone(M.quotes:peek())
	quotes[line] = q.text
	ui.batch(function()
		M.quotes:set(quotes)
		M.text:set(Quote.add(M.text:peek(), line))
	end)
	M.focus:add(1)
end

function M.attach_quote(q: Quote.Quote, key: string?)
	for _, item in M.peek_cargo(key) do
		if item.kind == "annotation" and item.quote and Quote.same({ text = item.quote, who = item.name, from = item.from }, q) then
			if key == nil then
				M.focus:add(1)
			end
			return
		end
	end
	M.push_cargo(key, Quote.chip(q, chip_id("quote")))
	if key == nil then
		M.focus:add(1)
	end
end

function M.next_annotation(): number
	local index = 0
	for _, item in M.cargo:peek() do
		if item.kind == "annotation" and item.index then
			index = math.max(index, item.index)
		end
	end
	return index + 1
end

function M.attach_annotation(pick: { [string]: any }, extra: { tab: string?, marker: number? }?): (string, number)
	local index = M.next_annotation()
	local with_index = table.clone(pick)
	with_index.index = index
	local id = chip_id("pick")
	M.cargo:push(Annotation.chip(with_index, id, extra))
	return id, index
end

function M.note_cargo(id: string, note: string)
	local list = table.clone(M.cargo:peek())
	for i, item in list do
		if item.id == id then
			local next_item = table.clone(item)
			next_item.note = if note ~= "" then note else nil
			list[i] = next_item
		end
	end
	M.cargo:set(list)
end

function M.peek_cargo(key: string?): { any }
	if key == nil or here:peek() == key then
		return M.cargo:peek()
	end
	local d = kept:peek()[key]
	return if d and type(d.cargo) == "table" then d.cargo else {}
end

function M.cargo_of(key: string): { any }
	if here:get() == key then
		return M.cargo:get()
	end
	local d = kept:get()[key]
	return if d and type(d.cargo) == "table" then d.cargo else {}
end

local function set_cargo(key: string, list: { any })
	if here:peek() == key then
		M.cargo:set(list)
		return
	end
	local all = table.clone(kept:peek())
	local d = table.clone(all[key] or { text = "", cargo = {}, quotes = {} })
	d.cargo = list
	all[key] = d
	kept:set(all)
end

function M.set_cargo_of(key: string, list: { any })
	set_cargo(key, list)
end

function M.push_cargo(key: string?, item: any)
	if item.path and item.mention == nil then
		local top = 0
		for _, other in M.peek_cargo(key) do
			if type(other.mention) == "number" and other.mention > top then
				top = other.mention
			end
		end
		item.mention = top + 1
	end
	if key == nil or here:peek() == key then
		M.cargo:push(item)
		return
	end
	local list = table.clone(M.peek_cargo(key))
	table.insert(list, item)
	set_cargo(key, list)
end

function M.take_cargo_of(key: string): { any }
	local list = M.peek_cargo(key)
	if #list > 0 then
		set_cargo(key, {})
	end
	return list
end

function M.restore_cargo_of(key: string, list: { any })
	local all = table.clone(list)
	for _, item in M.peek_cargo(key) do
		table.insert(all, item)
	end
	set_cargo(key, all)
end

function M.insert_cargo_chips(items: { any }, target: { text: State<string>, atoms: State<{ ComposerAtoms.AtomEntry }> }?)
	if #items == 0 then
		return
	end
	local text_state = if target then target.text else M.text
	local atoms_state = if target then target.atoms else M.atoms
	local next_text = text_state:peek()
	local next_atoms = ComposerAtoms.live(atoms_state)
	local caret_byte = #next_text
	local changed = false
	for _, item in items do
		local spec = Carried.chip_spec(item)
		if spec then
			next_text, next_atoms, caret_byte = ComposerAtoms.splice_insert(next_text, next_atoms, #next_text, #next_text, spec, true)
			changed = true
		end
	end
	if changed then
		ComposerAtoms.apply(text_state, atoms_state, next_text, next_atoms, nil, caret_byte)
	end
end

function M.attach_files(files: { any }, key: string?): { any }
	local added: { any } = {}
	for _, f in files do
		local raw = f.name or f.path or "file"
		local name = AttachmentMentions.friendly_name(raw)
		local picture = is_image(name) and previewable_image(f.path, f.size)
		local item = {
			id = chip_id("file"),
			kind = if picture then "image" else "file",
			name = name,
			src = if picture then f.path else nil,
			path = f.path,
		}
		M.push_cargo(key, item)
		table.insert(added, item)
	end
	if key == nil then
		M.focus:add(1)
	end
	return added
end

function M.drop_files(files: { any }, key: string?, target: { text: State<string>, atoms: State<{ ComposerAtoms.AtomEntry }> }?)
	local added = M.attach_files(files, key)
	if target or key == nil then
		M.insert_cargo_chips(added, target)
	end
end

function M.attach_pasted_image(path: string, key: string?)
	local existing: { string } = {}
	for _, item in M.peek_cargo(key) do
		if type(item.name) == "string" then
			table.insert(existing, item.name)
		end
	end
	M.attach_files({ { name = AttachmentMentions.pasted_name(existing), path = path } }, key)
end

function M.add_to_chat(paths: { string }, root: string?, key: string?): { any }
	local have: { [string]: any } = {}
	for _, item in M.peek_cargo(key) do
		if item.path then
			have[item.path] = item
		end
	end
	local here = false
	local now = sessions.now:peek()
	for _, p in now.projects do
		if p.path == root and p.device == now.here then
			here = true
		end
	end
	local attached: { any } = {}
	local seen: { [string]: boolean } = {}
	for _, rel in paths do
		local at = if root and root ~= "" then `{root}/{rel}` else rel
		if not seen[at] then
			seen[at] = true
			local existing = have[at]
			if existing then
				table.insert(attached, existing)
			else
				local name = string.match(rel, "([^/]+)/?$") or rel
				local picture = here and is_image(name) and previewable_image(at, nil)
				local item = {
					id = chip_id("file"),
					kind = if picture then "image" else "file",
					name = name,
					src = if picture then at else nil,
					meta = string.match(rel, "^(.*)/[^/]+$"),
					path = at,
					rel = rel,
					on_host = true,
				}
				have[at] = item
				M.push_cargo(key, item)
				table.insert(attached, item)
			end
		end
	end
	if key == nil then
		M.focus:add(1)
	end
	return attached
end

M.open_model = ui.shared("chat.composer.open_model", 0)
M.composer_shown = ui.shared("chat.composer.shown", 0)
local function composers(): number
	local n: any = M.composer_shown:peek()
	return if type(n) == "number" then n elseif n then 1 else 0
end
function M.composer_mounted()
	M.composer_shown:set(composers() + 1)
end
function M.composer_gone()
	M.composer_shown:set(math.max(0, composers() - 1))
end
function M.open_model_picker(): boolean
	if composers() <= 0 then
		return false
	end
	M.open_model:set(M.open_model:peek() + 1)
	return true
end

M.dropping = ui.shared("chat.dropping", {} :: { [string]: boolean })
M.dropping_own = ui.shared("chat.dropping_own", {} :: { [string]: boolean | string })

local function over_in(map: any, zone: string, inside: boolean, what: string?)
	local now = map:peek()
	local want = if inside then (what or true) else nil
	if now[zone] == want then
		return
	end
	local next = table.clone(now)
	next[zone] = want
	map:set(next)
end

function M.over(zone: string, inside: boolean, what: string?)
	over_in(M.dropping, zone, inside, what)
end

-- (What the window's own drags carry: a sidebar session, a Control room
-- reference. Their end is always heard.)
local function own_drag(what: any): boolean
	return what == "session" or what == "ref"
end

local function any_files(map: any): boolean
	for _, what in map:get() do
		if not own_drag(what) then
			return true
		end
	end
	return false
end

function M.carrying(): boolean
	return any_files(M.dropping)
end

function M.carrying_session(): boolean
	for _, what in M.dropping:get() do
		if what == "session" then
			return true
		end
	end
	return false
end

local function let_go_in(map: any): boolean
	local next, any = {}, false
	for zone, what in map:peek() do
		if own_drag(what) then
			next[zone] = what
		else
			any = true
		end
	end
	if any then
		map:set(next)
	end
	return any
end

function M.let_go(): boolean
	local page = let_go_in(M.dropping)
	local own = let_go_in(M.dropping_own)
	return page or own
end

local STALE_MS = 8000
local SETTLE_MS = 300
local settled = false
ui.effect(function()
	settled = false
	if any_files(M.dropping) or any_files(M.dropping_own) then
		ui.after(SETTLE_MS, function()
			settled = true
		end)
		ui.after(STALE_MS, function()
			M.let_go()
		end)
	end
end)
ui.effect(function()
	if ui.window.active:get() == false then
		M.let_go()
	end
end)

function M.pointer_back()
	if settled then
		M.let_go()
	end
end

function M.mention_chat(id: string, key: string?)
	if not ChatLinks.valid(id) then
		return
	end
	for _, item in M.peek_cargo(key) do
		if item.kind == "chat" and item.chat == id then
			return
		end
	end
	local title, mark = nil :: string?, nil :: string?
	for _, c in sessions.now:peek().chats do
		if c.id == id then
			title, mark = c.title, c.agent
		end
	end
	if title == nil then
		for _, list in sessions.now:peek().children or {} do
			for _, c in list do
				if c.id == id then
					title, mark = c.title, c.agent
				end
			end
		end
	end
	M.push_cargo(key, { id = chip_id("chat"), kind = "chat", name = ChatLinks.title(title), chat = id, mark = mark })
end

function M.mention_ref(ref: any, key: string?)
	local Ref = orch_ref()
	if not Ref then
		return
	end
	local r = Ref.of({ ref = ref })
	if not r then
		return
	end
	for _, item in M.peek_cargo(key) do
		if item.kind == "ref" and item.ref and item.ref.kind == r.kind and item.ref.id == r.id then
			return
		end
	end
	M.push_cargo(key, { id = chip_id("ref"), kind = "ref", name = Ref.token(r), ref = table.clone(r), icon = Ref.ICON[r.kind or ""] })
end

local chat_asks = ui.shared("chat.asks", {} :: { [string]: string })
function M.chat_of(id: string): { title: string, mark: string?, status: string?, detail: string? }?
	local now = sessions.now:get()
	local found: any = nil
	for _, c in now.chats do
		if c.id == id then
			found = c
			break
		end
	end
	if not found then
		for _, c in now.archived or {} do
			if c.id == id then
				found = c
				break
			end
		end
	end
	if not found then
		for _, list in now.children or {} do
			for _, c in list do
				if c.id == id then
					found = c
					break
				end
			end
			if found then
				break
			end
		end
	end
	if not found then
		return nil
	end
	local title = string.match(string.gsub(found.title or "", "%s+", " "), "^%s*(.-)%s*$") or ""
	local status = found.status
	if status == "input" and chat_asks:get()[id] == "approval" then
		status = "approval"
	elseif status == nil and found.parent ~= nil and (found.updated or 0) <= (found.created or 0) then
		status = "connecting"
	end
	return {
		title = if title ~= "" then title else string.sub(id, 1, 8),
		mark = found.agent,
		status = status,
		detail = sessions.ran_on(found),
	}
end

function M.chat_link(title: string, id: string): string
	return ChatLinks.link(title, id) or ""
end

local function workspace_paths(payload: any): { string }?
	if type(payload) == "table" and type(payload.paths) == "table" and #payload.paths > 0 then
		return payload.paths
	end
	return nil
end

local function zone_props(
	map: any,
	zone: string,
	key: string?,
	landed: (() -> ())?,
	target: { text: State<string>, atoms: State<{ ComposerAtoms.AtomEntry }> }?,
	refs: boolean?
): { [string]: any }
	local function ref_in(payload: any): any
		local Ref = if refs then orch_ref() else nil
		return if Ref then Ref.of(payload) else nil
	end
	local function land()
		map:set({})
		if landed then
			landed()
		end
	end
	return {
		on_file_hover = function(inside: boolean)
			over_in(map, zone, inside)
		end,
		on_file_drop = function(files: { any })
			M.drop_files(files, key, target)
			land()
		end,
		drop_when = function(payload: any): boolean
			return workspace_paths(payload) ~= nil or (type(payload) == "table" and type(payload.session) == "string") or ref_in(payload) ~= nil
		end,
		on_drag_over = function(payload: any)
			local what = if type(payload) == "table" and type(payload.session) == "string" then "session" elseif ref_in(payload) then "ref" else nil
			over_in(map, zone, true, what)
		end,
		on_drag_leave = function()
			over_in(map, zone, false)
		end,
		on_hover = function(inside: boolean)
			if inside then
				M.pointer_back()
			end
		end,
		on_drop = function(payload: any)
			local paths = workspace_paths(payload)
			if paths then
				local items = M.add_to_chat(paths, payload.root, key)
				if target or key == nil then
					M.insert_cargo_chips(items, target)
				end
			elseif type(payload) == "table" and type(payload.session) == "string" then
				M.mention_chat(payload.session, key)
			elseif ref_in(payload) then
				M.mention_ref(ref_in(payload), key)
			end
			land()
		end,
	}
end

function M.drop_zone(zone: string): { [string]: any }
	return zone_props(M.dropping, zone, nil)
end

function M.own_drop_zone(
	zone: string,
	key: string,
	landed: () -> (),
	target: { text: State<string>, atoms: State<{ ComposerAtoms.AtomEntry }> }?,
	refs: boolean?
): ({ [string]: any }, () -> boolean, () -> boolean, () -> boolean)
	return zone_props(M.dropping_own, zone, key, landed, target, refs),
		function(): boolean
			local what = M.dropping_own:get()[zone]
			return what ~= nil and not own_drag(what)
		end,
		function(): boolean
			return M.dropping_own:get()[zone] == "session"
		end,
		function(): boolean
			return M.dropping_own:get()[zone] == "ref"
		end
end

function M.attach_comment(c: {
	file: string?,
	path: string?,
	line: number,
	body: string,
	root: string?,
	to: number?,
	side: string?,
	snippet: string?,
	plugin: string?,
	key: string?,
	session: string?,
}): string
	local id = chip_id("comment")
	local file = c.file or c.path or ""
	local root = c.root
	if not c.file and root and root ~= "" and string.sub(file, 1, #root + 1) == root .. "/" then
		file = string.sub(file, #root + 2)
	end
	local name = string.match(file, "([^/]+)$") or file
	local to = if c.to and c.to > c.line then c.to else nil
	local item = {
		id = id,
		kind = "comment",
		name = if to then `{name}:{c.line}–{to}` else `{name}:{c.line}`,
		meta = (string.gsub(c.body, "%s+", " ")),
		file = file,
		path = c.path or file,
		root = root,
		line = c.line,
		to = to,
		side = if c.side == "L" or c.side == "R" then c.side else nil,
		snippet = c.snippet,
		body = c.body,
		plugin = c.plugin,
		key = c.key,
	}
	M.push_cargo(c.session, item)
	return id
end

function M.plugin_comments(): { [string]: { [string]: { id: string, session: string } } }
	local out: { [string]: { [string]: { id: string, session: string } } } = {}
	local function take(cargo: { any }?, session: string)
		for _, item in cargo or {} do
			if item.kind == "comment" and type(item.plugin) == "string" and type(item.key) == "string" then
				out[item.plugin] = out[item.plugin] or {}
				out[item.plugin][item.key] = { id = item.id, session = session }
			end
		end
	end
	take(M.cargo:get(), here:get())
	for session, draft in kept:get() do
		take(draft.cargo, session)
	end
	return out
end

function M.move_comment(id: string, line: number)
	local list = M.cargo:peek()
	for i, item in list do
		if item.id == id and item.kind == "comment" then
			local next = table.clone(item)
			next.line = line
			local name = string.match(item.file or "", "([^/]+)$") or item.file or ""
			next.name = `{name}:{line}`
			M.cargo:set_key({ i }, next)
			return
		end
	end
end

function M.update_comment(id: string, body: string)
	local list = M.cargo:peek()
	for i, item in list do
		if item.id == id and item.kind == "comment" then
			local next = table.clone(item)
			next.body = body
			next.meta = (string.gsub(body, "%s+", " "))
			M.cargo:set_key({ i }, next)
			return
		end
	end
end

local function sync_annotation_atoms(
	cargo: { any },
	atoms: { ComposerAtoms.AtomEntry },
	changed: boolean
): ({ ComposerAtoms.AtomEntry }, boolean)
	if #atoms == 0 then
		return atoms, changed
	end
	local by_id: { [string]: any } = {}
	for _, item in cargo do
		if item.kind == "annotation" and item.annotation and type(item.id) == "string" then
			by_id[item.id] = item
		end
	end
	if next(by_id) == nil then
		return atoms, changed
	end
	local out: { ComposerAtoms.AtomEntry }? = nil
	for i, a in atoms do
		local cid = if a.data then a.data.cargo_id else nil
		local item = if cid then by_id[cid] else nil
		if item and a.data then
			local tok = Annotation.token(item.annotation)
			if a.data.link ~= tok then
				local updated: { ComposerAtoms.AtomEntry } = out or table.clone(atoms)
				out = updated
				local next_data = table.clone(a.data)
				next_data.link = tok
				updated[i] = {
					id = a.id,
					from = a.from,
					to = a.to,
					data = next_data,
					style = a.style,
				}
			end
		end
	end
	if out then
		return out, true
	end
	return atoms, changed
end

function M.remove_cargo(id: string)
	local left = {}
	for _, item in M.cargo:peek() do
		if item.id ~= id then
			table.insert(left, item)
		end
	end
	local next_cargo = M.renumber(left)
	local next_text, next_atoms, changed = ComposerAtoms.remove_by_cargo(M.text:peek(), ComposerAtoms.live(M.atoms), id)
	next_atoms, changed = sync_annotation_atoms(next_cargo, next_atoms, changed)
	ui.batch(function()
		M.cargo:set(next_cargo)
		if changed then
			ComposerAtoms.apply(M.text, M.atoms, next_text, next_atoms)
		end
	end)
end

function M.draft_of(key: string): { text: string, atoms: { ComposerAtoms.AtomEntry }, cargo: { any }, chosen: { [string]: boolean } }
	if here:get() == key then
		return { text = M.text:get(), atoms = ComposerAtoms.live(M.atoms), cargo = M.cargo:get(), chosen = M.chosen:get() }
	end
	local d = kept:get()[key]
	return {
		text = if d and type(d.text) == "string" then d.text else "",
		atoms = if d and type(d.atoms) == "table" then d.atoms else {},
		cargo = if d and type(d.cargo) == "table" then d.cargo else {},
		chosen = if d and type(d.chosen) == "table" then d.chosen else {},
	}
end

function M.track_draft_of(key: string)
	if here:get() == key then
		M.text:len()
		M.atoms:len()
		M.cargo:get()
		M.chosen:get()
	else
		kept:len()
	end
end

function M.chosen_of(key: string): { [string]: boolean }
	if here:get() == key then
		return M.chosen:get()
	end
	local d = kept:get()[key]
	return if d and type(d.chosen) == "table" then d.chosen else {}
end

function M.draft_size_of(key: string): number
	if here:peek() == key then
		return Draft.size(M.text)
	end
	local d = kept:peek()[key]
	return if d and type(d.text) == "string" then #d.text else 0
end

function M.peek_text_of(key: string): string
	if here:peek() == key then
		return M.text:peek()
	end
	local d = kept:peek()[key]
	return if d and type(d.text) == "string" then d.text else ""
end

function M.set_draft_of(key: string, field: string, value: any)
	if here:peek() == key then
		if field == "text" then
			M.text:set(value)
		elseif field == "atoms" then
			M.atoms:set(value)
		else
			M.chosen:set(value)
		end
		return
	end
	local all = table.clone(kept:peek())
	local d = table.clone(all[key] or { text = "", atoms = {}, cargo = {}, quotes = {} })
	d[field] = value
	all[key] = d
	kept:set(all)
end

function M.remove_cargo_of(key: string, id: string)
	if here:peek() == key then
		M.remove_cargo(id)
		return
	end
	local all = table.clone(kept:peek())
	local d = all[key]
	if not d then
		return
	end
	d = table.clone(d)
	local left = {}
	for _, item in d.cargo or {} do
		if item.id ~= id then
			table.insert(left, item)
		end
	end
	d.cargo = M.renumber(left)
	local next_text, next_atoms, changed = ComposerAtoms.remove_by_cargo(d.text or "", d.atoms, id)
	next_atoms, changed = sync_annotation_atoms(d.cargo, next_atoms, changed)
	if changed then
		d.text = next_text
		d.atoms = next_atoms
	end
	all[key] = d
	kept:set(all)
end

function M.renumber(list: { any }): { any }
	local n = 0
	local out = {}
	for _, item in list do
		if item.kind == "annotation" and item.element ~= nil and item.index then
			n += 1
			if item.index ~= n then
				local next_item = table.clone(item)
				next_item.index = n
				if type(item.annotation) == "table" then
					local a = table.clone(item.annotation)
					a.index = n
					next_item.annotation = a
				end
				item = next_item
			end
		end
		table.insert(out, item)
	end
	return out
end

local here_device = ui.computed(function(): string?
	for _, d in sessions.devices:get() or {} do
		if d.here then
			return d.id
		end
	end
	return nil
end)

local function account_key(device: string?): string
	if device == nil or device == here_device:get() then
		return ""
	end
	if cloud.on_device(device) or device == cloud.device() then
		return "cloud"
	end
	return device
end

local CURSOR_OWN = { "default", "auto", "composer", "vega", "grok", "cursor-grok" }
local function cursor_pool(model: string): string
	for _, prefix in CURSOR_OWN do
		if model == prefix or string.find(model, `^{prefix}[%-%.]`) then
			return "Cursor"
		end
	end
	return "Other"
end

local function antigravity_group(model: string): string
	local id = string.lower(string.match(model, "^[^/]+/(.+)$") or model)
	return if string.find(id, "gemini", 1, true) then "Gemini" else "Claude & GPT"
end

local function group_windows(account: any, harness: string, model: string): { any }?
	if harness ~= "antigravity" then
		return nil
	end
	local group = `{antigravity_group(model)} `
	local mine = {}
	for _, w in account.windows do
		if string.sub(w.label, 1, #group) == group then
			table.insert(mine, { label = string.sub(w.label, #group + 1), used = w.used })
		end
	end
	return mine
end

local function account_used(account: any, harness: string, model: string): number?
	if harness == "cursor" then
		local id = string.match(model, "^[^/]+/(.+)$") or model
		local pool = cursor_pool(id)
		for _, w in account.windows do
			if w.label == pool then
				return w.used
			end
		end
	end
	local most: number? = nil
	for _, w in group_windows(account, harness, model) or account.windows do
		most = if most then math.max(most, w.used) else w.used
	end
	return most
end

local function account_detail(account: any, harness: string, model: string): string
	if account.error and (not account.active or #account.windows == 0) then
		return account.error
	end
	local function said(w: any): string
		return `{w.label} {math.floor(w.used * 100 + 0.5)}%`
	end
	local mine = group_windows(account, harness, model)
	local parts: { string } = {}
	if mine and #mine == 0 then
		local group: string? = nil
		for _, w in account.windows do
			local named, span = string.match(w.label, "^(.+) (%S+)$")
			local part = said({ label = span or w.label, used = w.used })
			if named and named ~= group then
				group = named
				part = `{named}: {part}`
			end
			table.insert(parts, part)
		end
	else
		for _, w in mine or account.windows do
			table.insert(parts, said(w))
		end
	end
	return table.concat(parts, " · ")
end

local function per_provider(harness: string, list: { any }?): boolean
	if agents.logins:get()[harness] ~= nil then
		return true
	end
	for _, a in list or {} do
		if a.provider ~= nil then
			return true
		end
	end
	return false
end

function M.model_accounts(device: () -> string?): any
	ui.effect(function()
		agents.watch_device(account_key(device()))
	end)
	local function listed(harness: string): { any }?
		local on = agents.on_device:get()[account_key(device())]
		return on and on[harness]
	end
	return {
		accounts = function(harness: string, model: string, provider: string?): { any }?
			local all = listed(harness)
			if not all then
				return nil
			end
			local list = all
			if provider and per_provider(harness, all) then
				list = {}
				for _, a in all do
					if a.provider == provider then
						table.insert(list, a)
					end
				end
			end
			local out = table.create(#list)
			for i, a in list do
				out[i] = {
					id = a.id,
					email = a.email,
					plan = a.plan,
					active = a.active,
					can_switch = a.can_switch,
					used = account_used(a, harness, model),
					detail = account_detail(a, harness, model),
				}
			end
			return out
		end,
		account_group = function(harness: string, provider: string?): any
			if not provider or not per_provider(harness, listed(harness)) then
				return nil
			end
			local offer = (agents.logins:get()[harness] or {})[provider]
			local name = if offer then offer.name else nil
			for _, a in listed(harness) or {} do
				if not name and a.provider == provider then
					name = a.group
				end
			end
			if not name then
				return nil
			end
			local key = account_key(device())
			if offer and offer.login then
				return {
					name = name,
					add = locale.s("ds.provider_card.add_named_account", { name = offer.login }),
					on_add = function()
						agents.target(if key == "" then nil else key)
						route.settings("providers")
						agents.sign_in_to(harness, provider)
					end,
				}
			elseif offer and offer.key and key == "" then
				return {
					name = name,
					add = locale.s("ds.model_picker.add_key", { name = offer.key }),
					on_add = function()
						agents.target(nil)
						route.settings("providers")
						agents.key_request:set(`{harness}:{provider}`)
					end,
				}
			end
			return { name = name }
		end,
		on_account = function(harness: string, id: string)
			agents.switch_on(account_key(device()), harness, id):after(function() end, function()
				toast.show { title = locale.s("chat.composer.account_not_switched"), tone = "warning" }
			end)
		end,
		on_accounts_open = function()
			agents.refresh_device(account_key(device()))
		end,
		-- An agent that lists no models, signed out (its tab's "Sign in"):
		-- Settings → Providers, on the composer's device, where it signs in.
		on_sign_in = function(_harness: string)
			local key = account_key(device())
			agents.target(if key == "" then nil else key)
			route.settings("providers")
		end,
	}
end

return M
