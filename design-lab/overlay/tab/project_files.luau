local SavedNames = require("../engine/saved_names")
local ui = require("./pointer").ui
local M = {}

-- Send pictures one at a time. A project can be much larger than a single
-- service message. Never retransmit the image bytes as document metadata.
-- `file` (optional): a file already picked, dropped or recent, instead of the
-- dialog. A design file opened from a file becomes that design's file (file_session).
function M.open(zeron, ready, ticket, designFileOnly, file)
	local service = zeron.service()
	local FileSession = require("./file_session")
	local function endPicker(action)
		if ticket then
			service:call("design_file_picker", {action=action, ticket=ticket}):after(function() end, function() end)
		end
	end
	local function fail(why)
		endPicker("fail")
		zeron.toast("Open design · " .. tostring(why))
	end
	local function chosen(files)
		local f = files and files[1]
		if not f then
			endPicker("cancel")
			return
		end
		-- (lane 03) a type another lane imports itself (lane 20 web captures) goes there, never to the document import
		if FileSession.take(f, {where = "open", file = file}) then
			endPicker("cancel")
			return
		end
		local filename = if type(f) == "table" then f.name or "" else ""
		local ext = filename:lower():match("%.([a-z]+)$")
		local file_fields = ext == SavedNames.KEY or filename:lower():match("%design file%.json$")
		if (ticket or designFileOnly) and not file_fields then return fail("Select a design file file") end
		local artifact = if ext == "html" or ext == "htm" then "html" elseif ext == "zip" then "zip" else nil
		local name = if file_fields then filename:sub(1, if ext == SavedNames.KEY then -5 else -10) else filename:gsub("%.[%w]+$", "")
		local readable, pending = pcall(function()
			return if artifact then ui.read_file(f, { base64 = true }) else ui.read_file(f)
		end)
		if not readable then
			return fail(if file then "This Zeron build cannot read dropped files yet. Use Open instead." else pending)
		end
		if artifact then
			zeron.toast("Importing static artwork locally…")
		elseif file_fields then
			zeron.toast("Opening " .. filename .. "…")
		end
		FileSession.grant(f)
		local args_text = nil
		local function linked(result)
			if type(result) == "table" and result.did and file_fields and type(f) == "table" and f.path then
				FileSession.linked_open(result, f, if #(args_text or "") <= 24 * 1048576 then args_text else nil)
			end
			ready(result)
		end
		pending:after(function(text)
			args_text = text
			local args = {
				text = text,
				name = if name ~= "" then name else nil,
				format = if file_fields then SavedNames.KEY else artifact,
				source = if type(f) == "table" then f.path else nil,
			}
			local parts = if file_fields then f[SavedNames.HOST_COMPANIONS_FIELD] or {} else {}
			local function start()
			local assets = {}
			local function nextItem(i)
				local item = parts[i]
				while item and not item.url:match("^%.?/?images/") do
					table.insert(assets, item)
					i += 1
					item = parts[i]
				end
				if not item then
					if #assets > 0 then
						args.assets = assets
					end
					if ticket then
						args.ticket, args.action, args.source = ticket, "import", nil
					end
					service:call(if ticket then "design_file_picker" else "import", args, { timeout = 120 }):after(linked, fail)
				else
					service:call("image_put", { base64 = item.data }, { timeout = 60 }):after(function(img)
						table.insert(assets, { url = item.url, key = img.key })
						nextItem(i + 1)
					end, function()
						-- Let the existing missing-pictures picker repair this link.
						nextItem(i + 1)
					end)
				end
			end
			nextItem(1)
			end
			if file_fields and #parts == 0 and type(f) == "table" and not f[SavedNames.HOST_COMPANIONS_FIELD] then
				-- a dropped or recent design file: its companions through the host, if it can
				FileSession.companions_of(f, function(found)
					parts = found
					start()
				end)
			else
				start()
			end
		end, fail)
	end
	if file then
		chosen({ file })
		return
	end
	ui.open_files({ title = "Open design", [SavedNames.HOST_COMPANIONS] = true }):after(chosen, fail)
end

function M.listen(zeron, kind)
	local service = zeron.service()
	local function show(e, fallbackPage)
		local title = e.name or "Design"
		if not utf8.len(title) then title = "Design" end
		local tab = {kind=kind, title=title, icon="palette", data={key=e.did,did=e.did}}
		if utf8.len(tab.title) > 80 then tab.title = tab.title:sub(1, utf8.offset(tab.title, 80) - 1) .. "…" end
		if e.chat then tab.session = e.chat else tab.page = {plugin="design-lab",id=fallbackPage} end
		ui.invoke("plugin.design-lab.open_tab", tab)
	end
	ui.command {
		id="open-file", title="Open design file project…", menu="File",
		run=function()
			local panel = zeron.context("panel")
			M.open(zeron, function(result)
				if not result.did then return end
				show({chat=panel and panel.session, did=result.did, name=result.name}, "workspace")
				if result.warnings and result.warnings[1] then zeron.toast(result.warnings[1]) end
			end, nil, true)
		end,
	}
	service:on("design_file_picker", function(e)
		service:call("design_file_picker", {action="claim", ticket=e.ticket}):after(function(reply)
			if not reply.accepted then return end
			M.open(zeron, function(result)
				if result.error then zeron.toast(result.error) end
				if result.warnings and result.warnings[1] then zeron.toast(result.warnings[1]) end
			end, e.ticket)
		end, function() zeron.toast("Could not open the file format picker") end)
	end)
	service:on("design_file_opened", function(e)
		-- The active route may have changed while the picker was open.
		show(e, "designs")
	end)
end

function M.archive(uiHost, service, file, name, result, done, fail)
	local zip = uiHost.zip(file)
	local function add(i)
		local item = result.assets and result.assets[i]
		if not item then
			zip:close():after(done, fail)
			return
		end
		local function write(data)
			zip:add(item.name, data):after(function()
				add(i + 1)
			end, fail)
		end
		if item.key then
			service:call("image_get", { key = item.key }):after(function(img)
				write({ base64 = img.base64 })
			end, fail)
		else
			write(item.text)
		end
	end
	zip:add(name .. SavedNames.EXT, result.text):after(function()
		add(1)
	end, fail)
end

-- The title bar's file control (lane 03): the design's file and its state, and
-- Save, Save As, autosave, compare, reload and recovery in one menu. The design file
-- and .zip copies stay in that menu and in Ctrl+P.
function M.exports(source, Kit, L, Look, _save)
	return require("./file_session").chip(source, Kit, L, Look)
end
return M
