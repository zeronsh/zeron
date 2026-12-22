--!nonstrict
-- Lane 12: the media clipboard's (tab/media_clipboard.luau) links to other lanes, attached by the
-- Shell, which sits above all of them. The media clipboard can't require them itself: lane 03's
-- file session requires it back, lane 14's library code reaches the file session, and lane 08's
-- patch makes tab/ia_clip reach lane 03 through the extension index.
--
--   ui.on_cleanup(require("./p12_host").attach(ext_ctx))
--
-- For the window (module services, the same for every editor; given again at each attach):
--   documents   lane 03's file session: dropped or pasted files that aren't pictures
--   ia_newer    lane 08's in-app clipboard is newer than the system one (the board pastes it)
-- For this editor, on its extension ctx:
--   ctx.p12_board_paste(target, page, plain)  lane 14's library paste on this editor's view, with the
--                                             key's target and page, else `plain`
--   ctx.p12_closed                            true once the editor has unmounted (late callbacks stop)

local M = {}

local function file_session(): any?
	local ok, fs = pcall(function()
		return require("./file_session")
	end)
	return if ok and type(fs) == "table" and type(fs.drop) == "function" then fs else nil
end

local function ia_newer(): (() -> boolean)?
	local ok, ia = pcall(function()
		return require("./ia_clip")
	end)
	if not ok or type(ia) ~= "table" or type(ia.newer) ~= "function" then
		return nil
	end
	return function(): boolean
		return ia.newer() == true
	end
end

-- The media clipboard's window services (what this window's lanes provide).
function M.provide()
	local ok, Media = pcall(function()
		return require("./media_clipboard")
	end)
	if ok and type(Media) == "table" and type(Media.provide) == "function" then
		Media.provide({ documents = file_session(), ia_newer = ia_newer() })
	end
end

local function libraries(): any?
	local ok, Lib = pcall(function()
		return require("./libraries")
	end)
	if ok and type(Lib) == "table" and type(Lib.paste) == "function" then
		return Lib
	end
	return nil
end

local function open_page(source: any): string?
	local p = type(source) == "table" and source.page
	local ok, v = pcall(function(): any
		return if type(p) == "table" and p.peek then p:peek() else nil
	end)
	return if ok and type(v) == "string" then v else nil
end

-- Hooks for the editor `ctx` (a Shell's extension ctx); returns its release, for ui.on_cleanup.
function M.attach(ctx: any): () -> ()
	M.provide()
	ctx.p12_closed = nil
	ctx.p12_board_paste = function(target: string?, page: string?, plain: () -> ())
		local Lib = libraries()
		if not Lib then
			plain()
			return
		end
		local src = ctx.source
		if type(Lib.for_ctx) == "function" then
			local okf, view = pcall(Lib.for_ctx, ctx, ctx.source)
			if okf and view ~= nil then
				src = view
			end
		end
		if page ~= open_page(ctx.source) and type(src) == "table" then
			-- (the page changed while the clipboard answered: the paste goes where the key was
			-- pressed; the editor's view keys stay so its dialog opens in this editor)
			local view = src
			src = setmetatable({
				lib_editor = rawget(view, "lib_editor"),
				lib_source = rawget(view, "lib_source"),
				page = { peek = function()
					return page
				end },
			}, { __index = view, __newindex = view })
		end
		Lib.paste(src, target, plain)
	end
	return function()
		ctx.p12_closed = true
		ctx.p12_board_paste = nil
	end
end

return M
