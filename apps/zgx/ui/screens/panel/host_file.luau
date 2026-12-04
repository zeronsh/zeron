-- A file outside the chat's folder, in a tab of its chat's panel: a path
-- someone wrote in a reply that no folder of the chat holds (`/tmp/x.log`,
-- another repository's file), on this device or on the one the chat is on.
-- Read-only: the file is read by its whole path through the host
-- (screens/files/api `read_host`, never written), and shows in the design
-- system's file viewer as the Files pane's files do (code with its lines,
-- Markdown set for reading, an image; too big, not text, not a file: why,
-- as Files says it). Nothing is typed into it.
--
-- Over the viewer, a bar says what this is: "Outside the chat's folder" (and
-- "On another device" when it is), and, when the file is on this Mac, Open
-- in Default App and Reveal in Finder (the host opens a whole path only
-- from a click: screens/files/api's `absolute`); when it's on another
-- device, Download (screens/files/download: where to save it, then its text
-- as the file held it, or its bytes as they are). A picture on another
-- device is read as its bytes (screens/files/api `read_bytes`, once, as the
-- tab opens; one over the host's 8 MiB as text too, up to 10 MiB) and shows as
-- an image; a binary file that isn't one keeps its "not text" notice, and so
-- does one on a device from before that call.
--
--   HostFile.Tab { tab = tab.id, path = tab.path, device = tab.device?,
--                  project = …, session = …, escape_hint = string? }
--   HostFile.show_line(id, at)    once the file shows in tab `id`, its editor
--                                 goes to `at` (a line, or `{ line, column?,
--                                 end_line? }`), the line washed
--   HostFile.close(id)            a tab closed: what's kept for it let go
--
-- A tab is `{ kind = "file", path = <whole path>, device = <id?> }`, kept
-- with the panel's tabs like a files tab (screens/panel/state), so it comes
-- back with a reload and with the chat. Its file is read as it shows, every
-- time: what was read isn't kept. A file that's gone or can't be reached is
-- the viewer's error, with Try Again.

local ds = require("@ds")
local FileViewer = require("@ds/file_viewer")
local api = require("@app/screens/files/api")
local paths = require("@app/screens/files/paths")
local Download = require("@app/screens/files/download")

type Doc = FileViewer.Doc

local M = {}

-- How big a file opens (the host's limit for ReadHostFile, as Files').
local LIMIT = 8 * 1024 * 1024
local BAR_H = 36
local IMAGE = { png = true, jpg = true, jpeg = true, gif = true, webp = true }

-- Lines asked for, by tab: once its file shows, its editor goes there.
M.lines = ui.state("host_file_lines", {} :: { [string]: any })

function M.show_line(id: string, at: any)
	M.lines:set_key(id, at)
end

function M.close(id: string)
	M.lines:set_key(id, nil)
end

local function ext(path: string): string
	return string.lower(string.match(path, "%.([^%./]+)$") or "")
end

local function message(err: any): string
	return if type(err) == "table" and err.message then tostring(err.message) else tostring(err)
end

-- Whether `path` is a whole path on its device (a Mac's or Linux's `/…`,
-- Windows' `C:\…` or a share's): not `~/…`, not a relative one. Only a whole
-- path is read or opened.
function M.whole(path: string): boolean
	return string.sub(path, 1, 1) == "/" or string.sub(path, 1, 2) == "\\\\" or string.match(path, "^%a:[\\/]") ~= nil
end

-- The words for each code `read_host` fails with (the host says them bare:
-- src/files.rs `host_file_error`); anything else is the host's own line.
local WORDS = {
	not_found = "panel.host_file.not_found",
	blocked = "panel.host_file.blocked",
	network_path = "panel.host_file.network_path",
	not_a_file = "panel.host_file.not_file",
	changed = "panel.host_file.changed",
	garbled = "panel.host_file.garbled",
	no_root = "panel.host_file.no_root",
	offline = "files.workspace.offline",
}

-- A file that couldn't be read: what the viewer shows, and whether Open and
-- Reveal apply (it's there, only too big; and `path` is a whole one: nothing
-- canonical came back to open by).
local function error_doc(path: string, err: any): (Doc, boolean)
	local code = message(err)
	if code == "too_large" then
		-- (Its size isn't known: it wasn't read.)
		return { path = path, state = "large", absolute = path }, M.whole(path)
	end
	local key = WORDS[code]
	return {
		path = path,
		state = "error",
		absolute = path,
		error = if key then ui.t(key):get() else code,
	}, false
end

-- A file as read: what the viewer shows of it, whether it's a thing Open and
-- Reveal can take (any file that's there), and whether it's a binary file on
-- another device, whose bytes may be a picture (read next).
local function doc_of(path: string, f: api.File): (Doc, boolean, boolean)
	local absolute = f.absolute or path
	local d: Doc = { path = path, state = "ready", size = f.size, absolute = absolute }
	local why = f.readonly
	if f.text == nil and (why == "notRegularFile" or why == "symlink") then
		-- (A folder, a pipe, a link to nothing: the reply says what, not an error.)
		d.state = "error"
		d.error = ui.t("panel.host_file.not_file"):get()
		return d, true, false
	end
	if IMAGE[ext(path)] and f.here == true then
		d.image = absolute
	elseif IMAGE[ext(path)] or f.encoding == "binary" then
		-- (On another device: its bytes say if it's a picture.)
		d.state = "binary"
		return d, true, f.here ~= true
	elseif why == "tooLarge" or f.truncated then
		d.state = "large"
	elseif f.text == nil then
		d.state = "error"
		d.error = ui.t("files.workspace.unreadable_text"):get()
	else
		d.text = f.text
	end
	return d, true, false
end

-- The device this Mac is, if the account says (a fixture mounts without it).
local sessions: any = nil
do
	local ok, found = pcall(function()
		return (require :: any)("@account/sessions")
	end)
	if ok then
		sessions = found
	end
end

-- A device as a tab keeps it: nil for this Mac (none given, or the id of this
-- one), else its id. Two links to one file, one by this Mac's own id and one
-- by none, are one tab.
function M.device(device: string?): string?
	if device == nil or device == "" then
		return nil
	end
	local here = if sessions and sessions.here then sessions.here:peek() else nil
	return if here ~= nil and here == device then nil else device
end

-- Whether a file on `device` is on this Mac, before it's been read to say so.
local function on_this_mac(device: string?): boolean
	return M.device(device) == nil
end

M.Tab = ui.component(function(props: { tab: string, path: string, device: string?, project: any?, session: any?, escape_hint: string? }): Node
	local id, path, device = props.tab, props.path, M.device(props.device)
	local chat = paths.target_of(props.project, props.session)
	-- (Only the device says where: the whole path stands alone.)
	local target: api.Target = { chat = if chat then chat.chat else nil, device = device }

	local doc = ui.use_state(nil :: Doc?)
	-- Whether it's on this Mac; whether Open and Reveal apply to what's there.
	local here = ui.use_state(on_this_mac(device))
	local can_open = ui.use_state(false)
	-- Its path as the engine names it: what Open and Reveal go by.
	local absolute = ui.use_state(path)
	-- What went wrong with Open or Reveal: the words' key, and the host's own.
	local trouble = ui.use_state(nil :: { what: string, why: string }?)
	local reveal_line = ui.use_state(nil :: any)
	-- The file as read, what Download saves: set while it brought text.
	local read = ui.use_state(nil :: api.File?)
	-- Whether Download saves its bytes (a binary file or a picture on another
	-- device, which brought no text), not the text above.
	local raw = ui.use_state(false)
	-- The picture of another device kept here (a file of the app's cache), which
	-- Download saves without asking the device again.
	local kept = ui.use_state(nil :: string?)

	-- Reads of the file never overlap: the latest one's answer is the one shown
	-- (a tab let go answers to nobody).
	local generation = 0
	ui.on_cleanup(function()
		generation += 1
	end)
	local function load()
		generation += 1
		local mine = generation
		ui.batch(function()
			trouble:set(nil)
			can_open:set(false)
			read:set(nil)
			raw:set(false)
			kept:set(nil)
			doc:set({ path = path, state = "loading", absolute = path })
		end)
		-- What the tab shows once it's settled: `f` is the read, nil when
		-- it failed (so, on another device); `bytes` whether Download
		-- saves the file's bytes; `src` the picture kept here, if one is.
		local function show(d: Doc, f: api.File?, open: boolean, bytes: boolean, src: string?)
			local mac = f ~= nil and f.here == true
			ui.batch(function()
				here:set(mac)
				absolute:set(d.absolute or path)
				can_open:set(open and mac and M.whole(d.absolute or path))
				-- (Not only when it shows: a text between 1 and 8 MiB is "large" here, and whole.)
				read:set(if f ~= nil and Download.downloadable(f) then f else nil)
				raw:set(bytes)
				kept:set(src)
				doc:set(d)
			end)
		end
		-- A file on another device that isn't text there (binary, or over
		-- the 8 MiB the host reads as text): its bytes, once, say if it's a
		-- picture (at most 10 MiB). The tab stays loading until they do.
		-- `d` is what shows if it isn't one, `f` the read, nil when it
		-- was too big to read.
		local function ask_bytes(d: Doc, f: api.File?, open: boolean)
			api.read_bytes(target, path):after(function(b: any)
				if mine ~= generation then
					return
				end
				local src: string? = nil
				if type(b) == "table" and b.image == true and type(b.src) == "string" then
					src = b.src
					d.state = "ready"
					d.image = b.src
					d.size = if type(b.size) == "number" then b.size else d.size
				end
				show(d, f, open, true, src)
			end, function(err: any)
				if mine ~= generation then
					return
				end
				local code = message(err)
				if code == "too_large" and f == nil then
					-- (Past what's sent too: as it was, nothing to save.)
					show(d, f, open, false, nil)
				elseif WORDS[code] or code == "too_large" then
					-- (It went away, or can't be reached now: as a read says it.)
					local ed, eopen = error_doc(path, err)
					ui.batch(function()
						can_open:set(eopen and on_this_mac(device))
						doc:set(ed)
					end)
				else
					-- (A device from before the call, or one that can't say: what
					-- there was. Download tries again and says why.)
					show(d, f, open, code ~= "unsupported", nil)
				end
			end)
		end
		api.read_host(target, path):after(function(f: api.File)
			if mine ~= generation then
				return
			end
			local d, open, binary = doc_of(path, f)
			if binary then
				ask_bytes(d, f, open)
			else
				show(d, f, open, false, nil)
			end
		end, function(err: any)
			if mine ~= generation then
				return
			end
			local d, open = error_doc(path, err)
			if message(err) == "too_large" and not on_this_mac(device) then
				ask_bytes(d, nil, open)
				return
			end
			ui.batch(function()
				can_open:set(open and on_this_mac(device))
				doc:set(d)
			end)
		end)
	end
	-- (A beat after it's built, so a build begun again starts it again.)
	ui.after(0, load)

	-- A line asked for (a link to `path:12`), handed to the editor once the
	-- file shows: the editor goes there and washes it.
	ui.effect(function()
		local want = M.lines:get()[id]
		local d = doc:get()
		if want ~= nil and d and d.state == "ready" then
			ui.batch(function()
				M.lines:set_key(id, nil)
				reveal_line:set(want)
			end)
		end
	end)

	local function show(call: (api.Target, string, boolean?) -> any, what: string)
		call(target, absolute:peek(), true):after(function() end, function(err: any)
			trouble:set({ what = what, why = message(err) })
		end)
	end
	local function openable(): boolean
		return here:get() and can_open:get()
	end
	local name = string.match(path, "[^/]+$") or path

	local bar = ui.row {
		id = "host-file-bar",
		w_full = true,
		h = BAR_H,
		shrink = 0,
		px = "$space.3",
		gap = "$space.2",
		items = "center",
		border_sides = { 0, 0, 1, 0 },
		border_color = "$border.subtle",
		ds.Badge { ui.t("panel.host_file.outside"), size = "sm" },
		ui.show(function(): boolean
			return not here:get()
		end, ds.Badge { ui.t("panel.host_file.other_device"), size = "sm" }),
		ui.div { grow = 1 },
		ui.show(openable, ds.Button {
			ui.t("ds.file_viewer.reveal"),
			tone = "ghost",
			size = "sm",
			on_click = function()
				show(api.reveal, "files.workspace.not_revealed")
			end,
		}),
		ui.show(function(): boolean
			local f = read:get()
			return not here:get() and ((f ~= nil and Download.downloadable(f)) or raw:get())
		end, ds.Button {
			ui.t("panel.host_file.download"),
			id = "host-file-download",
			tone = "secondary",
			size = "sm",
			on_click = function()
				local f = read:peek()
				if f then
					Download.save(f, absolute:peek())
				elseif raw:peek() then
					-- (By the path asked: the engine's own is one of its device.)
					local src = kept:peek()
					if src then
						Download.save_cached(src, target, path)
					else
						Download.save_bytes(target, path)
					end
				end
			end,
		}),
		ui.show(openable, ds.Button {
			ui.t("ds.file_viewer.binary.open_default"),
			tone = "secondary",
			size = "sm",
			on_click = function()
				show(api.open_external, "files.workspace.not_opened")
			end,
		}),
	}

	local notice = ui.show(function(): boolean
		return trouble:get() ~= nil
	end, ds.Banner {
		edge = true,
		tone = "warning",
		title = function(): string
			local t = trouble:get()
			return if t then ui.t(t.what, { name = name, platform = ds.Locale.platform() }):get() else ""
		end,
		body = function(): string
			local t = trouble:get()
			return if t then t.why else ""
		end,
		on_dismiss = function()
			trouble:set(nil)
		end,
	})

	return ui.column {
		id = "host-file",
		w_full = true,
		h_full = true,
		min_h = 0,
		bar,
		notice,
		FileViewer {
			id = "host-file-viewer",
			doc = doc,
			readonly = true,
			-- (The whole path, in the code's face: there's no folder to be in.)
			head = "path",
			limit = LIMIT,
			reveal_line = reveal_line,
			escape_hint = props.escape_hint,
			on_retry = function()
				load()
			end,
			w_full = true,
			grow = 1,
			min_h = 0,
		},
	}
end)

return M
