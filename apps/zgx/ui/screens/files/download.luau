-- A file of another device saved here ("Download"): read
-- through the host as Files reads it — `files.read` for a file of the chat's
-- folder, `files.read_host` for one outside it, by its whole path — then
-- written where the reader chooses (`ui.save_file`, the system's save
-- panel; `ui.write_file`, the only way a script writes a file, and only
-- the one picked).
--
-- A text comes through the host as text and is written as the file held it:
-- the engine reads it with its CRLF as LF and its BOM off (`line_ending`,
-- `encoding`); both are put back. What isn't text (a binary file, a picture,
-- a text over the host's 8 MiB) is read again as its bytes
-- (`api.read_bytes`, `ReadHostFileChunk`, at most 10 MiB) and written byte for
-- byte; beyond that cap a toast says it's too big. A folder, a text in an
-- encoding Zeron can't read, and a device from before the bytes call (which
-- brings no bytes: `unsupported`) say so, and nothing is written.
--
--   Download.bytes(file)             what the file held, as a string, or nil
--                                    when the read brought no text
--   Download.downloadable(file)      whether `bytes` has them (cheap: a header
--                                    shows its button by this)
--   Download.wants_bytes(file)       whether a read that brought no text may
--                                    still be saved as bytes (binary, too big)
--   Download.run(target, path, host, name?)
--       reads `path` (`host`: by `files.read_host`, a whole path; else
--       `files.read`, one of the folder), asks where to save it, writes it;
--       a toast says how it went. `name` is the one the panel suggests
--       (the path's last part by default).
--   Download.save(file, path)        the same from a file already read: where
--       to save it, the write, the toast (a viewer's header has read it)
--   Download.save_cached(src, target, path, name?)
--       the same from the picture kept here (`src`); read again from the
--       device if it's gone from there
--   Download.save_bytes(target, path, name?)
--       the bytes of a file of another device (a whole path, or the folder's
--       from `target.root`), read, then where to save it and the write

local ds = require("@ds")
local api = require("@app/screens/files/api")

local M = {}

local BOM = "\239\187\191"

-- The words (keys) for each code a read fails with: the host's own, bare
-- (src/files.rs `host_file_error`), the ones Files' tab shows.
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
	-- (A text that was cut short isn't the file.)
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

-- A read with no text to save: whether its bytes might be (a folder, a link to
-- nothing and a text in an encoding Zeron can't read have none, as before).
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

-- Why a read brought nothing to save, as a line.
local function nothing_to_save(file: api.File): string
	local why = file.readonly
	if file.text == nil and (why == "notRegularFile" or why == "symlink") then
		return ui.t("panel.host_file.not_file"):get()
	elseif why == "unsupportedEncoding" then
		return ui.t("files.download.unsupported_encoding"):get()
	elseif file.truncated == true or why == "tooLarge" then
		-- (Over what a device from before the bytes call reads as text.)
		return ui.t("files.download.too_large_text"):get()
	end
	return ui.t("files.download.not_text"):get()
end

-- A code a read failed with as a line: the words for it, or the host's own.
local function words(code: string): string
	local key = WORDS[code]
	return if key then ui.t(key):get() else code
end

-- Where to save `data` (text, or `{ base64 = … }` for any bytes), then writing it.
local function write(name: string, data: any)
	local asked = ui.save_file { title = ui.t("files.download.title"):get(), name = name }
	asked:after(function(picked: any)
		-- (Cancelled: nothing to say.)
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

-- The bytes of `path` read, then saved. `before` says what to toast when the
-- device brings no bytes (it's from before the call): what the read of the
-- file said (a line), or nothing, and the failure itself.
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

-- A picture the tab shows, from the file kept here (`src`, the `read_bytes` of
-- its opening): no round trip, and it works with the device off. Gone from
-- the cache (a day old), it's read from the device again.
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
			-- (Past what the host reads as text, not past the bytes' 10 MiB:
			-- asked again, it says if it's too big.)
			save_bytes(target, path, name, function(): string
				return words(code)
			end)
			return
		end
		fail(shown, words(code))
	end)
end

return M
