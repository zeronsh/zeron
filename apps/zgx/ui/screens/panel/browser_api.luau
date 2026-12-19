-- A browser tab's host side, behind one module so tests can stand in for it (ui/panel_fixture.luau): zgx's web page and its view, opening a page in the system's b

local M = {}

function M.web(id: string, options: any?): any
	if options then
		return (ui :: any).web(id, options)
	end
	return (ui :: any).web(id)
end

function M.view(props: any): Node
	return (ui :: any).webview(props)
end

function M.open_externally(url: string)
	if M.allowed(url) then
		ui.invoke("open_url", url)
	end
end

local LOCAL_FILE = "panel.browser_api.local_file"

local function local_file(text: string): boolean
	local drive = string.match(text, "^%a:[/\\]") ~= nil
	return (string.sub(text, 1, 1) == "/" and string.sub(text, 1, 2) ~= "//")
		or string.sub(text, 1, 1) == "\\"
		or text == "~"
		or string.sub(text, 1, 2) == "~/"
		or string.sub(text, 1, 2) == "./"
		or string.sub(text, 1, 3) == "../"
		or drive
end

local function loopback(host: string): boolean
	if host == "localhost" or string.match(host, "%.localhost$") then
		return true
	end
	if string.match(host, "^127%.%d+%.%d+%.%d+$") then
		return true
	end
	return host == "::1" or host == "0:0:0:0:0:0:0:1"
end

local function authority(rest: string): (string, string?, string?)
	local auth = string.match(rest, "^([^/?#]*)") or ""
	local host = string.match(auth, "^%[([^%]]+)%]") or string.match(auth, "^([^:]*)")
	local port = string.match(auth, "%]:(%d+)$") or (if string.match(auth, "^%[") then nil else string.match(auth, ":(%d+)$"))
	return auth, host, port
end

function M.normalize(input: string): (string?, string?)
	local text = string.match(input, "^%s*(.-)%s*$") or ""
	if text == "" then
		return nil, "panel.browser_api.empty"
	end
	if string.find(text, "%c") then
		return nil, "panel.browser_api.invalid_characters"
	end
	if local_file(text) then
		return nil, LOCAL_FILE
	end
	local head = string.match(text, "^([^/?#]*)") or text
	local host_port = string.match(head, ":(%d+)$") ~= nil
	local explicit = string.find(text, "://", 1, true) ~= nil
		or (string.find(text, ":", 1, true) ~= nil and not host_port and string.sub(text, 1, 1) ~= "[")
	local url = if explicit then text else `https://{text}`
	local scheme, rest = string.match(url, "^(%a[%w+.-]*)://(.*)$")
	if not scheme or not rest then
		return nil, "panel.browser_api.invalid"
	end
	scheme = string.lower(scheme)
	if scheme ~= "http" and scheme ~= "https" then
		return nil, "panel.browser_api.scheme"
	end
	local auth, host, port = authority(rest)
	if string.find(auth, "@", 1, true) then
		return nil, "panel.browser_api.credentials"
	end
	if not host or host == "" or string.find(host, "%s") then
		return nil, "panel.browser_api.invalid"
	end
	host = string.lower(host)
	if not explicit and loopback(host) then
		scheme = "http"
	end
	local path = string.sub(rest, #auth + 1)
	if path == "" or string.sub(path, 1, 1) ~= "/" then
		path = `/{path}`
	end
	local shown_host = if string.find(host, ":", 1, true) then `[{host}]` else host
	return `{scheme}://{shown_host}{if port then `:{port}` else ""}{path}`, nil
end

local KEEP_REFUSED = {
	[LOCAL_FILE] = true,
	["panel.browser_api.credentials"] = true,
	["panel.browser_api.scheme"] = true,
	["panel.browser_api.invalid_characters"] = true,
	["panel.browser_api.empty"] = true,
}

local function percent_encode(text: string): string
	return (string.gsub(text, "[^%w%-%._~]", function(c: string): string
		if c == " " then
			return "+"
		end
		return string.format("%%%02X", string.byte(c))
	end))
end

function M.search_url(words: string, engine: string): string
	local q = percent_encode(string.match(words, "^%s*(.-)%s*$") or words)
	return (string.gsub(engine, "%%s", function(): string
		return q
	end))
end

local function reads_as_address(text: string): boolean
	if string.find(text, "%s") then
		return false
	end
	if string.find(text, "://", 1, true) then
		return true
	end
	local head = string.match(text, "^([^/?#]*)") or text
	if string.match(head, ":%d+$") or string.sub(head, 1, 1) == "[" or string.match(head, "^[^.]+%.[^.]") then
		return true
	end
	local host = string.lower(string.match(head, "^([^:]*)") or head)
	return host == "localhost" or string.match(host, "%.localhost$") ~= nil
end

function M.resolve(input: string, engine: string?): (string?, string?, boolean?)
	local text = string.match(input, "^%s*(.-)%s*$") or ""
	local url, err = M.normalize(text)
	if url and reads_as_address(text) then
		return url, nil, false
	end
	if err and KEEP_REFUSED[err] then
		return nil, err, nil
	end
	if not engine or engine == "" then
		return url, err, false
	end
	return M.search_url(text, engine), nil, true
end

function M.allowed(url: string): boolean
	local scheme, rest = string.match(url, "^(%a[%w+.-]*)://(.*)$")
	if not scheme or not rest then
		return false
	end
	scheme = string.lower(scheme)
	if scheme ~= "http" and scheme ~= "https" then
		return false
	end
	local auth, host = authority(rest)
	return host ~= nil and host ~= "" and string.find(auth, "@", 1, true) == nil
end

function M.host_of(url: string?): string?
	if not url then
		return nil
	end
	local rest = string.match(url, "^%a[%w+.-]*://(.*)$")
	if not rest then
		return nil
	end
	local _, host = authority(rest)
	return if host and host ~= "" then host else nil
end

return M
