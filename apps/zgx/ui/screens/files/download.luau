-- A file of another device saved here (plan §6.3 "Download", §15 T6): read
-- through the host as Files reads it — `files.read` for a file of the chat's
-- folder, `files.read_host` for one outside it, by its whole path — then
-- written where the reader chooses (`ui.save_file`, the system's save
-- panel; `ui.write_file`, the only way a script writes a file, and only
-- the one picked).
--
-- What comes through the host is **text**: a binary file, a picture, a file
-- over the host's 8 MiB, a folder, say so and nothing is written. (The
-- engine hands no raw bytes of a file outside a picture's own read; that
-- needs an RPC of its own, which isn't this task's.) The text is written as the
-- file held it: the engine reads it with its CRLF as LF and its BOM off
-- (`line_ending`, `encoding`); both are put back.
--
--   Download.bytes(file)             what the file held, as a string, or nil
--                                    when the read brought no text
--   Download.downloadable(file)      whether `bytes` has them (cheap: a header
--                                    shows its button by this)
--   Download.run(target, path, host, name?)
--       reads `path` (`host`: by `files.read_host`, a whole path; else
--       `files.read`, one of the folder), asks where to save it, writes it;
--       a toast says how it went. `name` is the one the panel suggests
--       (the path's last part by default).
--   Download.save(file, path)        the same from a file already read: where
--       to save it, the write, the toast (a viewer's header has read it)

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
		-- (Over what the host reads: no text, its encoding unknown.)
		return ui.t("files.download.too_large"):get()
	end
	return ui.t("files.download.not_text"):get()
end

function M.save(file: api.File, path: string)
	local name = base_name(path)
	local data = M.bytes(file)
	if data == nil then
		fail(name, nothing_to_save(file))
		return
	end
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

function M.run(target: api.Target, path: string, host: boolean, name: string?)
	local shown = name or base_name(path)
	local read = if host then api.read_host else api.read
	read(target, path):after(function(file: api.File)
		M.save(file, name or path)
	end, function(err: any)
		local code = message(err)
		local key = WORDS[code]
		fail(shown, if key then ui.t(key):get() else code)
	end)
end

return M
