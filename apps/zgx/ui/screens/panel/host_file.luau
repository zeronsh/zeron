
local ds = require("@ds")
local FileViewer = require("@ds/file_viewer")
local api = require("@app/screens/files/api")
local paths = require("@app/screens/files/paths")
local Download = require("@app/screens/files/download")

type Doc = FileViewer.Doc

local M = {}

local LIMIT = 8 * 1024 * 1024
local BAR_H = 36
local IMAGE = { png = true, jpg = true, jpeg = true, gif = true, webp = true }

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

function M.whole(path: string): boolean
	return string.sub(path, 1, 1) == "/" or string.sub(path, 1, 2) == "\\\\" or string.match(path, "^%a:[\\/]") ~= nil
end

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

local function error_doc(path: string, err: any): (Doc, boolean)
	local code = message(err)
	if code == "too_large" then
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

local function doc_of(path: string, f: api.File): (Doc, boolean, boolean)
	local absolute = f.absolute or path
	local d: Doc = { path = path, state = "ready", size = f.size, absolute = absolute }
	local why = f.readonly
	if f.text == nil and (why == "notRegularFile" or why == "symlink") then
		d.state = "error"
		d.error = ui.t("panel.host_file.not_file"):get()
		return d, true, false
	end
	if IMAGE[ext(path)] and f.here == true then
		d.image = absolute
	elseif IMAGE[ext(path)] or f.encoding == "binary" then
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

local sessions: any = nil
do
	local ok, found = pcall(function()
		return (require :: any)("@account/sessions")
	end)
	if ok then
		sessions = found
	end
end

function M.device(device: string?): string?
	if device == nil or device == "" then
		return nil
	end
	local here = if sessions and sessions.here then sessions.here:peek() else nil
	return if here ~= nil and here == device then nil else device
end

local function on_this_mac(device: string?): boolean
	return M.device(device) == nil
end

M.Tab = ui.component(function(props: { tab: string, path: string, device: string?, project: any?, session: any?, escape_hint: string? }): Node
	local id, path, device = props.tab, props.path, M.device(props.device)
	local chat = paths.target_of(props.project, props.session)
	local target: api.Target = { chat = if chat then chat.chat else nil, device = device }

	local doc = ui.use_state(nil :: Doc?)
	local here = ui.use_state(on_this_mac(device))
	local can_open = ui.use_state(false)
	local absolute = ui.use_state(path)
	local trouble = ui.use_state(nil :: { what: string, why: string }?)
	local reveal_line = ui.use_state(nil :: any)
	local read = ui.use_state(nil :: api.File?)
	local raw = ui.use_state(false)
	local kept = ui.use_state(nil :: string?)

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
		local function show(d: Doc, f: api.File?, open: boolean, bytes: boolean, src: string?)
			local mac = f ~= nil and f.here == true
			ui.batch(function()
				here:set(mac)
				absolute:set(d.absolute or path)
				can_open:set(open and mac and M.whole(d.absolute or path))
				read:set(if f ~= nil and Download.downloadable(f) then f else nil)
				raw:set(bytes)
				kept:set(src)
				doc:set(d)
			end)
		end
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
					show(d, f, open, false, nil)
				elseif WORDS[code] or code == "too_large" then
					local ed, eopen = error_doc(path, err)
					ui.batch(function()
						can_open:set(eopen and on_this_mac(device))
						doc:set(ed)
					end)
				else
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
	ui.after(0, load)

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
