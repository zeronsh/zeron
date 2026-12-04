
local ds = require("@ds")
local api = require("@app/screens/files/api")

local M = {}

local BOM = "\239\187\191"

local WORDS = {
	not_found = "panel.host_file.not_found",
	blocked = "panel.host_file.blocked",
	network_path = "panel.host_file.network_path",
	not_a_file = "panel.host_file.not_file",
	changed = "panel.host_file.changed",
	garbled = "panel.host_file.garbled",
	no_root = "panel.host_file.no_root",
	too_large = "files.download.too_large",
	offline = "files.workspace.offline",
}

local function base_name(path: string): string
	return string.match(path, "([^/\\]+)[/\\]*$") or path
end

local function message(err: any): string
	return if type(err) == "table" and err.message then tostring(err.message) else tostring(err)
end

function M.bytes(file: api.File): string?
	if file.text == nil or file.truncated == true then
		return nil
	end
	local text: string = file.text
	if file.line_ending == "crlf" then
		text = (string.gsub(text, "\n", "\r\n"))
	end
	if file.encoding == "utf8Bom" then
		text = BOM .. text
	end
	return text
end

function M.downloadable(file: api.File): boolean
	return file.text ~= nil and file.truncated ~= true
end

function M.wants_bytes(file: api.File): boolean
	if M.downloadable(file) then
		return false
	end
	local why = file.readonly
	return not (file.text == nil and (why == "notRegularFile" or why == "symlink" or why == "unsupportedEncoding"))
end

local function fail(name: string, body: string?)
	ds.toast.show { title = ui.t("files.download.failed", { name = name }), body = body, tone = "danger" }
end

local function nothing_to_save(file: api.File): string
	local why = file.readonly
	if file.text == nil and (why == "notRegularFile" or why == "symlink") then
		return ui.t("panel.host_file.not_file"):get()
	elseif why == "unsupportedEncoding" then
		return ui.t("files.download.unsupported_encoding"):get()
	elseif file.truncated == true or why == "tooLarge" then
		return ui.t("files.download.too_large_text"):get()
	end
	return ui.t("files.download.not_text"):get()
end

local function words(code: string): string
	local key = WORDS[code]
	return if key then ui.t(key):get() else code
end

local function write(name: string, data: any)
	local asked = ui.save_file { title = ui.t("files.download.title"):get(), name = name }
	asked:after(function(picked: any)
		if not picked then
			return
		end
		ui.write_file(picked, data):after(function()
			ds.toast.show { title = ui.t("files.download.saved", { name = picked.name or name }), tone = "success" }
		end, function(err: any)
			fail(name, message(err))
		end)
	end, function(err: any)
		fail(name, message(err))
	end)
end

function M.save(file: api.File, path: string)
	local name = base_name(path)
	local data = M.bytes(file)
	if data == nil then
		fail(name, nothing_to_save(file))
		return
	end
	write(name, data)
end

local function save_bytes(target: api.Target, path: string, name: string?, before: (() -> string)?)
	local shown = base_name(name or path)
	api.read_bytes(target, path, true):after(function(file: any)
		write(shown, { base64 = file.base64 or "" })
	end, function(err: any)
		local code = message(err)
		fail(shown, if code == "unsupported" and before then before() else words(code))
	end)
end

function M.save_bytes(target: api.Target, path: string, name: string?)
	save_bytes(target, path, name, nil)
end

function M.save_cached(src: string, target: api.Target, path: string, name: string?)
	api.read_cached(src):after(function(file: any)
		write(base_name(name or path), { base64 = file.base64 or "" })
	end, function()
		save_bytes(target, path, name, nil)
	end)
end

function M.run(target: api.Target, path: string, host: boolean, name: string?)
	local shown = name or base_name(path)
	local read = if host then api.read_host else api.read
	read(target, path):after(function(file: api.File)
		if M.wants_bytes(file) then
			save_bytes(target, path, name, function(): string
				return nothing_to_save(file)
			end)
		else
			M.save(file, name or path)
		end
	end, function(err: any)
		local code = message(err)
		if code == "too_large" and host then
			save_bytes(target, path, name, function(): string
				return words(code)
			end)
			return
		end
		fail(shown, words(code))
	end)
end

return M
