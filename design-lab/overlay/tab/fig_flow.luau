--!nocheck
-- Lane 21: the window side of Figma import. Reads a .fig, asks the service
-- to scan it, opens the page sheet; pastes Figma's clipboard (falling back
-- to SVG text or a picture, and saying which); opens new designs.
local ui = require("./pointer").ui
local Sheet = require("./fig_sheet")
local Sdk = require("./fig_sdk")
local M = {}

-- Figma's text/html clipboard: a data-buffer span holding (figma)…(/figma)
-- (the same test as engine/fig_clip.luau; the window doesn't load engine code).
function M.is_figma(html: any): boolean
	return type(html) == "string" and html:find("(figma)", 1, true) ~= nil and html:find("data-buffer", 1, true) ~= nil
end

-- service calls go through the plugin SDK (the tab has no global zeron)
local function call(name: string, args: any, opts: any?, ok: any, bad: any)
	Sdk.call(name, args, opts, ok, bad)
end

local function msg(err: any): string
	local s = tostring(err)
	s = s:gsub("^bad_params: ", ""):gsub("^bad_file: ", "")
	return s
end
M.msg = msg

-- The panel's design tab for a design (what Designs → Open does).
function M.open_design(did: string, name: string?)
	local panel = Sdk.context("panel")
	local title = name or "Design"
	if not utf8.len(title) then
		title = "Design"
	end
	local tab = { kind = "design", title = title, icon = "palette", data = { key = did, did = did } }
	if panel and panel.session then
		tab.session = panel.session
	else
		tab.page = { plugin = "design-lab", id = "workspace" }
	end
	ui.invoke("plugin.design-lab.open_tab", tab)
end

function M.pictures(did: string, urls: any, toast)
	if type(urls) ~= "table" or #urls == 0 then
		return
	end
	-- (no file picker opens by itself: the person links them from Assets)
	toast(if #urls == 1 then "1 picture to link" else `{#urls} pictures to link`, "Link them from Assets")
end

local function is_fig(name: string): boolean
	local n = name:lower()
	return n:match("%.fig$") ~= nil or n:match("%.jam$") ~= nil
end
M.is_fig = is_fig

-- Reads a picked file and scans it. done(scan) or fail(text).
function M.scan(file: any, done: (any) -> (), fail: (string) -> ())
	local name = if type(file) == "table" then file.name or "" else ""
	ui.read_file(file, { base64 = true }):after(function(b64: string)
		call("fig_scan", { base64 = b64, name = (name:gsub("%.[%w]+$", "")) }, { timeout = 180 }, done, function(err)
			fail(msg(err))
		end)
	end, function(err)
		fail("Could not read " .. name .. ": " .. msg(err))
	end)
end

-- Ctrl+P "Import Figma file…": pick, scan, then choose pages in the sheet.
function M.pick(source, toast)
	ui.open_files({ title = "Import Figma file" }):after(function(files)
		local f = files and files[1]
		if not f then
			return
		end
		local name = if type(f) == "table" then f.name or "" else ""
		if not is_fig(name) then
			toast("Choose a .fig file", "Use File, Save local copy in Figma", "danger")
			return
		end
		toast("Reading " .. name)
		M.scan(f, function(scan)
			Sheet.open({ did = source.did, mode = "pages", scan = scan })
		end, function(err)
			toast("Figma import failed", err, "danger")
		end)
	end, function(err)
		toast("Figma import failed", msg(err), "danger")
	end)
end

-- Designs gallery: a .fig opens as a new design with every page.
function M.open_new(file: any, ready: (any) -> (), fail: (string) -> ())
	M.scan(file, function(scan)
		call("fig_import", { ticket = scan.ticket, destination = "new", name = scan.name }, { timeout = 300 }, function(res)
			ready(res)
		end, function(err)
			fail(msg(err))
		end)
	end, fail)
end

-- The clipboard's HTML, or nil without the grant or content.
function M.clip_html(): string?
	local ok, html = pcall(function()
		return ui.clipboard.read_html()
	end)
	if ok and type(html) == "string" and html ~= "" then
		return html
	end
	return nil
end

local function clip_text(): string?
	local ok, t = pcall(function()
		return ui.clipboard.read()
	end)
	return if ok and type(t) == "string" then t else nil
end

local function clip_picture(): string?
	for _, mime in { "image/png", "image/jpeg", "image/webp", "image/gif" } do
		local ok, v = pcall(function()
			return ui.clipboard.read_type(mime)
		end)
		if ok and type(v) == "string" and v ~= "" then
			return v
		elseif ok and type(v) == "table" and type(v.base64) == "string" then
			return v.base64
		end
	end
	return nil
end

local function current_page(did: string, done: (string?) -> ())
	call("page_view", { did = did }, nil, function(r)
		done(if type(r) == "table" and type(r.current) == "string" then r.current else nil)
	end, function()
		done(nil)
	end)
end

-- Paste: Figma layers first, then (explicit only) SVG text, then a picture.
-- `explicit`: from Ctrl+Shift+V or the palette, where fallbacks apply.
function M.paste(ctx, explicit: boolean, html: string?)
	local source, toast = ctx.source, ctx.toast
	if not source.did then
		return
	end
	local args: any = { did = source.did }
	html = html or M.clip_html()
	if M.is_figma(html) then
		args.html = html
	elseif explicit then
		local text = clip_text()
		if text and text:find("<svg", 1, true) then
			args.svg = text
		else
			local pic = clip_picture()
			if pic then
				args.picture = pic
			else
				local granted = pcall(function()
					return ui.clipboard.read_html()
				end)
				toast(if granted then "Nothing to paste from Figma" else "Allow clipboard access for Design Lab",
					if granted then "Copy layers in Figma, then paste here" else "Settings, Plugins, Design Lab", "danger")
				return
			end
		end
	else
		return
	end
	local sel = ctx.selection()
	if #sel == 1 then
		args.into = sel[1]
	end
	current_page(source.did, function(page)
		args.page = page
		call("fig_paste", args, { timeout = 180 }, function(res)
			if res.ids and #res.ids > 0 and source.select then
				source.select(res.ids)
			end
			local how = if res.kind == "figma" then "Pasted from Figma" elseif res.kind == "svg" then "Pasted as SVG" else "Pasted as a picture"
			local detail = if res.kind == "figma" and res.summary then res.summary[1] else nil
			toast(how, detail)
			if res.kind == "figma" and res.report and (#res.report.notes > 0 or #res.report.unresolved > 0) then
				Sheet.open({ did = source.did, mode = "report", report = res.report, summary = res.summary })
			end
			M.pictures(source.did, res.images, toast)
		end, function(err)
			toast("Paste from Figma failed", msg(err), "danger")
		end)
	end)
end

-- Import chosen pages (the sheet's button).
function M.import(source, scan, pages: { number }, destination: string, toast, done: (any?) -> ())
	local function go(page)
		local args = { ticket = scan.ticket, pages = pages, destination = destination, did = source.did, page = page, name = scan.name }
		call("fig_import", args, { timeout = 300 }, function(res)
			done(res)
			if destination == "new" then
				M.open_design(res.did, res.name)
			elseif res.ids and #res.ids > 0 and source.select then
				source.select(res.ids)
			end
			toast("Imported from Figma", res.summary and res.summary[1])
			M.pictures(res.did, res.images, toast)
		end, function(err)
			done(nil)
			toast("Figma import failed", msg(err), "danger")
		end)
	end
	if destination == "page" and source.did then
		current_page(source.did, go)
	else
		go(nil)
	end
end

function M.report(source, toast)
	if not source.did then
		return
	end
	call("fig_report", { did = source.did }, nil, function(r)
		if not r or not r.report then
			toast("No Figma import in this design")
			return
		end
		Sheet.open({ did = source.did, mode = "report", report = r.report, summary = r.report.summary })
	end, function(err)
		toast("Figma report unavailable", msg(err), "danger")
	end)
end

return M
