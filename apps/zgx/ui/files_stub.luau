local api = require("@app/screens/files/api")
local Syntax = require("@ds/syntax")
local highlighted = 0
do
	local made = Syntax.highlighter
	Syntax.highlighter = function(lang: string?): Syntax.Highlighter?
		local f = made(lang)
		if not f then
			return f
		end
		return function(line: string, state: any): ({ Syntax.Span }, any)
			highlighted += 1
			return f(line, state)
		end
	end
end
local highlights = ui.state("test_files_highlights", 0)
ui.command {
	id = "count_highlights",
	title = "Say how many lines were coloured",
	run = function()
		highlights:set(highlighted)
	end,
}
local Workspace = require("@app/screens/files/workspace")

local disk: { [string]: string } = {}
local dirs: { [string]: boolean } = {}
local revs: { [string]: number } = {}
local function lines(prefix: string, n: number): string
	local out = table.create(n)
	for i = 1, n do
		table.insert(out, `{prefix} line {i}`)
	end
	return table.concat(out, "\n") .. "\n"
end
for i = 1, 40 do
	disk[string.format("src/a%02d.txt", i)] = `a{i}\n`
end
for i = 1, 30 do
	disk[string.format("src/deep/d%02d.txt", i)] = `d{i}\n`
end
disk["long.txt"] = lines("long", 400)
disk["notes.md"] = "# Notes\n"
do
	local out = table.create(400)
	for i = 1, 400 do
		table.insert(out, `local value{i} = function(x: number): number return x * {i} end -- line {i}`)
	end
	disk["code.luau"] = table.concat(out, "\n") .. "\n"
end
disk["zeta.txt"] = "z\n"
do
	local out = table.create(600)
	for i = 1, 600 do
		table.insert(out, `row {i} ` .. string.rep("w", 300) .. " end")
	end
	disk["zwide.txt"] = table.concat(out, "\n") .. "\n"
end
disk["other/readme.txt"] = "other\n"

local function hash(text: string): string
	local h = 5381
	for i = 1, #text do
		h = (h * 33 + string.byte(text, i)) % 4294967296
	end
	return `h{h}`
end

local said: { string } = {}
local calls = ui.state("test_files_calls", "")
local function note(what: string)
	table.insert(said, what)
	calls:set(table.concat(said, ","))
end

local due: { () -> () } = {}
ui.every(16, function()
	if #due > 0 then
		local now = due
		due = {}
		for _, f in now do
			f()
		end
	end
	return true
end)
local function settle(value: any, err: string?): any
	return {
		await = function(_): any
			if err then
				error(err, 0)
			end
			return value
		end,
		after = function(_, ok: (any) -> (), fail: ((any) -> ())?)
			table.insert(due, function()
				if err then
					if fail then
						fail({ message = err })
					end
				else
					ok(value)
				end
			end)
		end,
	}
end

local function root_of(target: api.Target): string
	return if target.root == "/other" then "other/" else ""
end

local stub = api :: any
local away = ui.state("test_files_away", false)
stub.list = function(target: api.Target, dir: string): any
	note(`list:{dir}`)
	local base = root_of(target)
	local prefix = base .. (if dir == "" then "" else dir .. "/")
	local seen: { [string]: boolean } = {}
	local entries: { api.Entry } = {}
	local function add(rest: string, is_dir: boolean, size: number?)
		if seen[rest] then
			return
		end
		seen[rest] = true
		local path = if dir == "" then rest else `{dir}/{rest}`
		revs[base .. path] = revs[base .. path] or 1
		table.insert(entries, {
			name = rest,
			path = path,
			dir = is_dir,
			kind = if is_dir then "directory" else "file",
			size = size,
			ignored = string.find(path, "^build") ~= nil,
			readonly = false,
			rev = `r{revs[base .. path]}`,
		})
	end
	local function walk(path: string, text: string?)
		if string.sub(path, 1, #prefix) ~= prefix then
			return
		end
		local rest = string.sub(path, #prefix + 1)
		if base == "" and string.sub(rest, 1, 6) == "other/" and dir == "" then
			return
		end
		local cut = string.find(rest, "/", 1, true)
		if cut then
			add(string.sub(rest, 1, cut - 1), true)
		elseif rest ~= "" then
			add(rest, text == nil, if text then #text else nil)
		end
	end
	for path, text in disk do
		walk(path, text)
	end
	for path in dirs do
		walk(path, nil)
	end
	return settle({ checkout = "c1", can_move = true, can_delete = true, here = not away:peek(), truncated = false, entries = entries })
end
stub.read = function(target: api.Target, path: string): any
	note(`read:{path}`)
	local text = disk[root_of(target) .. path]
	if not text then
		return settle(nil, "file not found")
	end
	if string.find(path, "%.png$") then
		return settle({ checkout = "c1", path = path, hash = hash(text), size = #text, encoding = "binary", truncated = false, here = false })
	end
	return settle({ checkout = "c1", path = path, text = text, hash = hash(text), size = #text, encoding = "utf8", line_ending = "lf", truncated = false, here = true })
end
stub.image = function(_target: api.Target, path: string, checkout: string): any
	note(`image:{path}@{checkout}`)
	if path == "away.png" then
		return settle(nil, "The device is offline.")
	end
	return settle({ src = "assets/favicons/zgx.png", size = 1 })
end
stub.write = function(target: api.Target, request: api.Write): any
	note(`write:{request.path}`)
	local full = root_of(target) .. request.path
	local now = disk[full]
	if not now then
		return settle({ status = "conflict", reason = "deleted" })
	end
	if hash(now) ~= request.hash then
		return settle({ status = "conflict", reason = "changed", hash = hash(now) })
	end
	disk[full] = request.text
	return settle({ status = "written", hash = hash(request.text), size = #request.text })
end
stub.move = function(_target: api.Target, request: api.Move): any
	note(`move:{request.from}:{request.to}`)
	return settle({ status = "applied" })
end
stub.delete = function(_target: api.Target, request: api.Delete): any
	note(`delete:{request.path}`)
	return settle({ status = "applied" })
end
stub.create = function(target: api.Target, path: string, dir: boolean, _checkout: string): any
	note(`create:{path}`)
	local full = root_of(target) .. path
	if disk[full] or dirs[full] then
		return settle({ status = "rejected", reason = "destinationExists", message = "Something already has that name" })
	end
	if dir then
		dirs[full] = true
	else
		disk[full] = ""
	end
	return settle({ status = "applied" })
end
stub.reveal = function(_target: api.Target, path: string, absolute: boolean?): any
	note(`{if absolute then "reveal_abs" else "reveal"}:{path}`)
	return settle(nil)
end
stub.open_external = function(_target: api.Target, path: string, absolute: boolean?): any
	note(`{if absolute then "open_external_abs" else "open_external"}:{path}`)
	return settle(nil)
end

-- `links.resolve`, as the host answers it for a document's links
-- (screens/chat/links/api): a link in a preview is written against the
-- document's folder (`base_dir`), inline code with a folder against the
-- chat's (`root`); what's in the folder is the disk above. Noted per
-- candidate (`links:<source>:<text>`), the context as `test_links_ctx`
-- (`owner|device|root|base_dir|doc`).
do
	local links_api = (require :: any)("@app/screens/chat/links/api")
	local links_ctx = ui.state("test_links_ctx", "")
	local function whole_of(base: string, written: string): string?
		local parts = string.split(base, "/")
		for _, part in string.split(written, "/") do
			if part == ".." then
				if #parts <= 1 then
					return nil
				end
				table.remove(parts)
			elseif part ~= "" and part ~= "." then
				table.insert(parts, part)
			end
		end
		return table.concat(parts, "/")
	end
	links_api.resolve = function(ctx: any, candidates: { any }): any
		links_ctx:set(`{ctx.owner}|{ctx.device or "-"}|{ctx.root or "-"}|{ctx.base_dir or "-"}|{ctx.doc}`)
		local answers: { [string]: any } = {}
		for _, c in candidates do
			note(`links:{c.source}:{c.text}`)
			local written = string.gsub(c.text, "#.*$", "")
			local line = string.match(written, ":(%d+)$")
			written = string.gsub(written, ":%d+$", "")
			local explicit = string.match(written, "^%.%.?/") ~= nil
			local base = if c.source == "code" and not explicit then ctx.root else ctx.base_dir
			local whole = if string.sub(written, 1, 1) == "/" then written else whole_of(base or ctx.root, written)
			local root = ctx.root .. "/"
			if not whole then
				answers[c.id] = { kind = "missing" }
			elseif whole == ctx.root then
				answers[c.id] = { kind = "workspace_dir", path = "" }
			elseif string.sub(whole, 1, #root) ~= root then
				answers[c.id] = { kind = "outside_file", path = whole }
			else
				local rel = string.sub(whole, #root + 1)
				local dir = string.sub(rel, -1) == "/"
				rel = string.gsub(rel, "/+$", "")
				local is_dir = dir
				if not is_dir and not disk[rel] then
					local under = rel .. "/"
					for path in disk do
						if string.sub(path, 1, #under) == under then
							is_dir = true
							break
						end
					end
				end
				if is_dir then
					answers[c.id] = { kind = "workspace_dir", path = rel }
				elseif disk[rel] then
					answers[c.id] = { kind = "workspace_file", path = rel, line = tonumber(line), how = "literal" }
				else
					answers[c.id] = { kind = "missing" }
				end
			end
		end
		return settle(answers)
	end
end

-- Files outside any folder, by whole path (`files.read_host`): what the host
-- reads of them, on this Mac or (a `target.device`) on another. A path under
-- /tmp is reported by its canonical name, /private/tmp, as macOS's is; one
-- that isn't here is `not_found`; the rest are the host's other answers.
local outside: { [string]: string } = {
	["/tmp/outside/notes.md"] = "# Outside\n\nA note kept elsewhere.\n",
	["/tmp/outside/build.log"] = lines("build", 300),
	["/tmp/outside/other.log"] = "other\n",
}
local function canonical(path: string): string
	return (string.gsub(path, "^/tmp/", "/private/tmp/"))
end
-- Binary files on another device and what their bytes call brings
-- (`files.read_bytes`): "image" (a picture, shown), "binary" (is not one: as
-- a binary file, though named .png or not), or the error it fails with.
local BYTES_OF: { [string]: string } = {
	["/tmp/outside/fake.png"] = "binary",
	["/tmp/outside/old.png"] = "unsupported",
	["/tmp/outside/old.bin"] = "unsupported",
	["/tmp/outside/vanished.png"] = "not_found",
	["/tmp/outside/swapped.png"] = "not_a_file",
	["/tmp/outside/mega.bin"] = "too_large",
	["/tmp/outside/odd.png"] = "the device said something odd",
	["/tmp/outside/changing.png"] = "changed",
	["/tmp/outside/gone-cache.png"] = "picture",
}
-- Over the 8 MiB the host reads as a file (`read_host` says too_large), what
-- their bytes (to 10 MiB) bring: a picture, not one, or "too_large" again.
local BIG: { [string]: string } = {
	["/tmp/outside/nine.png"] = "picture",
	["/tmp/outside/nine.bin"] = "binary",
	["/tmp/outside/twenty.png"] = "too_large",
	["/tmp/outside/huge.log"] = "too_large",
}
local PICTURES: { [string]: boolean } = {
	["/tmp/outside/shot.png"] = true,
	["/tmp/outside/nine.png"] = true,
	["/tmp/outside/gone-cache.png"] = true,
}
-- (A picture kept here, as `read_bytes` gives it: flint.png stands for one that's
-- gone from the cache by the time it's wanted again.)
local function kept_of(path: string): string
	return if path == "/tmp/outside/gone-cache.png" then "assets/favicons/flint.png" else "assets/favicons/zgx.png"
end
-- A binary file's bytes, as `data = true` brings them in base64.
local BINARY_BASE64 = "AFBLAwQNChoKw6kAAQ=="
stub.read_bytes = function(target: api.Target, path: string, data: boolean?): any
	note(`read_bytes:{target.device or "here"}:{path}:{if data then "data" else "image"}`)
	if target.device == "off" then
		return settle(nil, "offline")
	end
	local failed = BYTES_OF[path] or BIG[path]
	if failed and failed ~= "binary" and failed ~= "picture" then
		return settle(nil, failed)
	end
	local image = PICTURES[path] == true
	local file: { [string]: any } = {
		name = string.match(path, "[^/]+$"),
		mime = if image then "image/png" else "application/octet-stream",
		size = 14,
		image = image,
	}
	if data then
		file.base64 = BINARY_BASE64
	elseif image then
		-- (A picture of the app's own, as a file kept here would be.)
		file.src = kept_of(path)
	end
	return settle(file)
end
-- A picture kept here, read back for Download (`files.read_cached`).
stub.read_cached = function(src: string): any
	note(`read_cached:{src}`)
	if src == "assets/favicons/flint.png" then
		return settle(nil, "gone")
	end
	return settle({ base64 = BINARY_BASE64 })
end
stub.read_host = function(target: api.Target, path: string): any
	note(`read_host:{target.device or "here"}:{path}`)
	if target.device == "off" then
		return settle(nil, "offline")
	elseif path == "/tmp/outside/huge.log" or path == "~/huge.log" or BIG[path] then
		return settle(nil, "too_large")
	elseif path == "/etc/zeron/secret" then
		return settle(nil, "blocked")
	elseif path == "//share/x.txt" then
		return settle(nil, "network_path")
	end
	local here = target.device == nil
	local common = { checkout = nil, path = canonical(path), absolute = canonical(path), here = here, truncated = false }
	local function file(extra: { [string]: any }): any
		local f = table.clone(common)
		for k, v in extra do
			f[k] = v
		end
		return settle(f)
	end
	if path == "/tmp/outside/dir" then
		return file({ readonly = "notRegularFile" })
	elseif path == "/tmp/outside/mid.log" then
		-- (Between the editable 1 MiB and the 8 MiB read: whole, but read-only
		-- and "too big to show".)
		local mid = lines("mid", 5)
		return file({ text = mid, hash = hash(mid), size = 2 * 1024 * 1024, encoding = "utf8", line_ending = "lf", readonly = "tooLarge" })
	elseif path == "/tmp/outside/blob.bin" then
		return file({ encoding = "binary", size = 4096 })
	elseif path == "/tmp/outside/shot.png" then
		-- (Where it is, a picture of the app's own, as `image`'s.)
		return file({ encoding = "binary", size = 1, absolute = if here then "assets/favicons/zgx.png" else nil })
	elseif BYTES_OF[path] ~= nil then
		-- (Binary files whose bytes say more: see `read_bytes`.)
		return file({ encoding = "binary", size = 14 })
	end
	local text = outside[path]
	if not text then
		return settle(nil, "not_found")
	end
	return file({ text = text, hash = hash(text), size = #text, encoding = "utf8", line_ending = "lf" })
end
ui.command {
	id = "outside_gone",
	title = "/tmp/outside/build.log removed",
	run = function()
		outside["/tmp/outside/build.log"] = nil
	end,
}
stub.search = function(_target: api.Target, query: string): any
	note(`search:{query}`)
	local found: { { path: string, dir: boolean } } = {}
	for path in disk do
		local name = string.match(path, "[^/]+$") or path
		if string.find(name, query, 1, true) then
			table.insert(found, { path = path, dir = false })
		end
	end
	return settle(found)
end
local watching: { [string]: boolean } = {}
stub.watch = function(key: string, _target: api.Target): any
	note(`watch:{key}`)
	local kept = watching[key] == true
	watching[key] = true
	return settle({ kept = kept })
end
stub.unwatch = function(key: string)
	note(`unwatch:{key}`)
end

local sequence = 0
local kept_frames: { [string]: { api.Frame } } = {}
local function tell(changes: { api.Change })
	sequence += 1
	local next_of = table.clone(api.events:peek())
	for key in watching do
		local n = next_of[key] or 1
		kept_frames[key] = kept_frames[key] or {}
		table.insert(kept_frames[key], { n = n, key = key, sequence = sequence, resync = false, changes = changes })
		next_of[key] = n + 1
	end
	api.events:set(next_of)
end
stub.frames = function(key: string, since: number): { api.Frame }
	local out = {}
	for _, f in kept_frames[key] or {} do
		if f.n > since then
			table.insert(out, f)
		end
	end
	return out
end

ui.command {
	id = "disk_add",
	title = "A file made in src",
	run = function()
		disk["src/a05b.txt"] = "new\n"
		tell({ { kind = "created", path = "src/a05b.txt" } })
	end,
}
ui.command {
	id = "disk_burst",
	title = "Files made in src, quickly",
	run = function()
		for i = 1, 4 do
			ui.after(i * 10, function()
				local path = `src/0{i}-new.txt`
				disk[path] = "b\n"
				tell({ { kind = "created", path = path } })
			end)
		end
	end,
}
ui.command {
	id = "disk_md_links",
	title = "A guide with a picture and a link",
	run = function()
		disk["docs/guide.md"] = "# Guide\n\n- [ ] Write it\n- [x] Plan it\n\n```\n- [ ] not a task\n```\n\n![shot](../shot.png)\n\nSee [the notes](../notes.md).\n"
		disk["shot.png"] = "png"
		tell({ { kind = "created", path = "docs/guide.md" }, { kind = "created", path = "shot.png" } })
	end,
}
-- A document in docs/ linking a source file at a line, a folder, a note
-- with an anchor and its own heading, and naming a path in code; the files
-- it points at.
ui.command {
	id = "disk_md_preview",
	title = "A document linking source files",
	run = function()
		disk["docs/x.md"] = "# Title\n\nSee [the source](../src/a.rs:12), [the folder](../src/), [the notes](../notes.md#intro), "
			.. "[deep](../src/deep/), [root](../), [outside](/tmp/outside/notes.md), [no such](../src/nope.rs) and [up](#tieu-de).\n\n## Tieu de\n\nAlso `src/a.rs`.\n"
		disk["src/a.rs"] = lines("fn", 30)
		tell({ { kind = "created", path = "docs/x.md" }, { kind = "created", path = "src/a.rs" } })
	end,
}
-- Another chat's pane built on the same folder after this one (a workspace is
-- the folder's, shared: its target is the last pane's).
ui.command {
	id = "another_chat_pane",
	title = "Another chat's pane on the folder",
	run = function()
		Workspace.get("here:/proj", { chat = "chat-2", root = "/proj" }, "proj")
	end,
}
ui.command {
	id = "disk_remote_images",
	title = "Pictures on another device",
	run = function()
		disk["shot.png"] = "png"
		disk["away.png"] = "png"
		tell({ { kind = "created", path = "shot.png" }, { kind = "created", path = "away.png" } })
	end,
}
ui.command {
	id = "disk_remove",
	title = "A file deleted in src",
	run = function()
		disk["src/a03.txt"] = nil
		tell({ { kind = "removed", path = "src/a03.txt" } })
	end,
}
ui.command {
	id = "disk_edit",
	title = "long.txt changed on disk",
	run = function()
		disk["long.txt"] = "changed elsewhere\n" .. disk["long.txt"]
		revs["long.txt"] = (revs["long.txt"] or 1) + 1
		tell({ { kind = "modified", path = "long.txt" } })
	end,
}
ui.command {
	id = "disk_delete",
	title = "long.txt deleted on disk",
	run = function()
		disk["long.txt"] = nil
		tell({ { kind = "removed", path = "long.txt" } })
	end,
}
ui.command {
	id = "make_file",
	title = "Make src/0-made.txt",
	run = function()
		Workspace.create(Workspace.get("here:/proj", { chat = "chat-1", root = "/proj" }, "proj"), "src/0-made.txt", false)
	end,
}
ui.command {
	id = "many_folders",
	title = "Open many folders",
	run = function()
		local pane = Workspace.get("here:/proj", { chat = "chat-1", root = "/proj" }, "proj")
		local first = Workspace.get("away:/one", { chat = "chat-x", root = "/one" }, "one")
		first.drafts:set_key("a.txt", { text = "edited", base = "orig" })
		local shared = 0
		for n = 1, 30 do
			local w = Workspace.get(`away:/f{n}`, { chat = `chat-{n}`, root = `/f{n}` }, `f{n}`)
			if w.drafts == first.drafts then
				shared += 1
			end
		end
		local again = Workspace.get("away:/one", { chat = "chat-x", root = "/one" }, "one")
		local kept = again.drafts:peek()["a.txt"]
		local same = Workspace.get("here:/proj", { chat = "chat-1", root = "/proj" }, "proj") == pane
		ui.state("test_files_kept", ""):set(`{if kept then kept.text else "lost"},shared:{shared},pane:{same}`)
	end,
}
ui.shared("plugins.menus", {} :: { any })
ui.command {
	id = "plugin_item",
	title = "A plugin adds a file menu item",
	run = function()
		ui.shared("plugins.menus", {} :: { any }):set({
			{ plugin = "counter", plugin_name = "Line Counter", kind = "file", id = "count", label = "Count Lines" },
		})
	end,
}
ui.command {
	id = "disk_edit_unheard",
	title = "long.txt changed on disk, its change not heard yet",
	run = function()
		disk["long.txt"] = "changed elsewhere\n" .. disk["long.txt"]
	end,
}

ui.command {
	id = "disk_hidden_files",
	title = "A dotfile and an ignored folder appear (Settings → Files' filter)",
	run = function()
		disk[".env"] = "SECRET=1\n"
		disk["build/out.txt"] = "out\n"
		tell({ { kind = "created", path = ".env" }, { kind = "created", path = "build/out.txt" } })
	end,
}

ui.command {
	id = "open_file",
	title = "Open long.txt",
	run = function()
		local w = Workspace.get("here:/proj", { chat = "chat-1", root = "/proj" }, "proj")
		Workspace.view(w, "pane:here:/proj").active:set("long.txt")
	end,
}
ui.command {
	id = "ask_delete",
	title = "Ask to delete zeta.txt",
	run = function()
		local w = Workspace.get("here:/proj", { chat = "chat-1", root = "/proj" }, "proj")
		Workspace.delete(w, { "zeta.txt" }, false)
	end,
}

do
	local comments = require("@app/screens/files/comments") :: any
	local staged = ui.state("test_files_comments", {} :: { any })
	local made = 0
	comments.available = function(): boolean
		return true
	end
	comments.add = function(c: any): string
		made += 1
		local id = `comment-{made}`
		note(`comment:{c.path}:{c.line}:{c.body}`)
		local list = table.clone(staged:peek())
		table.insert(list, { id = id, path = c.path, line = c.line, body = c.body })
		staged:set(list)
		return id
	end
	comments.of = function(_root: string?, path: string): { any }
		local out = {}
		for _, c in staged:get() do
			if c.path == path then
				table.insert(out, { id = c.id, line = c.line, body = c.body })
			end
		end
		return out
	end
	local function set(id: string, field: string, value: any)
		local list = table.clone(staged:peek())
		for i, c in list do
			if c.id == id then
				local next_c = table.clone(c)
				next_c[field] = value
				list[i] = next_c
			end
		end
		staged:set(list)
	end
	comments.edit = function(id: string, body: string)
		note(`comment-edit:{id}:{body}`)
		set(id, "body", body)
	end
	comments.move = function(id: string, line: number)
		set(id, "line", line)
	end
	comments.remove = function(id: string)
		note(`comment-remove:{id}`)
		local list = {}
		for _, c in staged:peek() do
			if c.id ~= id then
				table.insert(list, c)
			end
		end
		staged:set(list)
	end
end

return { settle = settle, note = note }
