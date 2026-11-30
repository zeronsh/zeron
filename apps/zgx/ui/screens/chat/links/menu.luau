-- A link's context menu by what it resolved to (plan §6.3), as entries for
-- ds/links `menu_for`. Open.menu asks the host (or its cache) what the link
-- names and calls this with the answer; every item acts through
-- `Open.act`, so a choice does what a click would (⌘ and ⌥ as its
-- modifiers), and an item whose way isn't there yet is left out:
--
--   workspace_file   Open · Reveal in Finder (the chat on this Mac) ·
--                    Copy path · Copy relative path
--                    (on another device: Open · Download · Copy path)
--   workspace_dir    Reveal in files (a panel that can) · Reveal in Finder
--                    (this Mac) · Copy path
--   outside_file     Open (the read-only tab, a panel that has one) · Open
--                    in default app · Reveal in Finder (this Mac) · Copy path
--   remote_outside   Open (likewise) · Download · Copy path
--   ambiguous        each candidate (a file: as an open file, outside the
--                    folder or not; a folder: revealed) · Copy as written
--   missing          Find in files (a panel that can) · Copy as written
--   chat             Open · Copy link (its Zeron link; `Menu.chat`)
--   web              Open · Copy link (a `zeron://settings/…` route)
--   not_link         Copy as written
--
-- Download (a file on another device, never a folder: the kind says which)
-- saves it here through `screens/files/download`, not through `act`: a click
-- on the link has no such meaning.
--
-- Not yet: "Open in ▸ editor" (zgx has no list of the editors installed).
--
--   Menu.entries(r, ctx, raw, act, host) -> { Entry }
--     r        the Resolution
--     ctx      the owner's Ctx (screens/chat/links/context)
--     raw      the link as written (Copy as written; menu "Open" of `web`)
--     act      Open.act
--     host     the owner's panel module (`open_host_file`, `reveal_dir`),
--              if loaded

local ds = require("@ds")
local Links = require("@ds/links")
local sessions = require("@account/sessions")
local api = require("@app/screens/chat/links/api")
local Find = require("@app/screens/chat/links/find")
local Download = require("@app/screens/files/download")

local M = {}

type Entry = Links.Entry

local function item(label: any, icon: string, on_select: () -> ()): Entry
	return { label = label, icon = icon :: any, on_select = on_select }
end

local function whole(ctx: any, path: string): string
	local root = ctx.root
	if not root or root == "" then
		return path
	end
	return `{(string.gsub(root, "/+$", ""))}/{path}`
end

-- ("Copy …" entries only where this VM may write the clipboard.)
local function copy(into: { Entry }, label: string, text: string)
	if Links.can_copy then
		table.insert(into, item(ui.t(label), "copy", function()
			Links.copy(text)
		end))
	end
end

-- Download: the file saved here, read from its device (`path` is the
-- folder's, or whole when it's outside it).
local function download(into: { Entry }, ctx: any, path: string, whole_path: boolean)
	table.insert(into, item(ui.t("chat.links.menu.download"), "download", function()
		Download.run({ chat = ctx.owner, device = ctx.device, root = ctx.root }, path, whole_path)
	end))
end

local function with_line(path: string, r: api.Resolution): string
	return if r.line then `{path}:{r.line}` else path
end

-- A chat's entries: Open, Copy link (the Zeron link the host makes for it).
function M.chat(id: string, open: () -> ()): { Entry }
	return Links.chat {
		open = open,
		copy = function()
			sessions.link(id):after(function(link: any)
				if type(link) == "string" then
					Links.copy(link)
				end
			end, function()
				ds.toast.show { title = ui.t("ds.links.link_not_ready"), tone = "danger" }
			end)
		end,
	}
end

function M.entries(r: api.Resolution, ctx: any, raw: string, act: (r: api.Resolution, ctx: any, mods: any?, raw: string?) -> (), host: any): { Entry }
	local out: { Entry } = {}
	local kind, path = r.kind, r.path
	-- (Only this Mac's own files go to its apps.)
	local here = ctx.here == true
	local function do_(mods: any?): () -> ()
		return function()
			act(r, ctx, mods, raw)
		end
	end
	if kind == "workspace_file" and path then
		table.insert(out, item(ui.t("ds.links.open"), "document", do_(nil)))
		if here then
			table.insert(out, item(ui.t("ds.links.reveal"), "folder", do_({ alt = true })))
		else
			download(out, ctx, path, false)
		end
		copy(out, "ds.links.copy_path", whole(ctx, path))
		if here then
			copy(out, "chat.links.menu.copy_relative", path)
		end
	elseif kind == "workspace_dir" and path then
		if host and host.reveal_dir then
			table.insert(out, item(ui.t("chat.links.menu.reveal_in_files"), "folder-with-files", do_(nil)))
		end
		if here then
			table.insert(out, item(ui.t("ds.links.reveal"), "folder", do_({ alt = true })))
		end
		copy(out, "ds.links.copy_path", whole(ctx, path))
	elseif (kind == "outside_file" or kind == "remote_outside") and path then
		-- (The read-only tab where the panel has one; on another device that
		-- is all there is to open.)
		if host and host.open_host_file then
			table.insert(out, item(ui.t("ds.links.open"), "document", do_(nil)))
		end
		if here and kind == "outside_file" then
			table.insert(out, item(ui.t("chat.links.menu.open_default"), "arrow-up-right", do_({ cmd = true })))
			table.insert(out, item(ui.t("ds.links.reveal"), "folder", do_({ alt = true })))
		elseif not here then
			-- (On the device it's on, by its whole path.)
			download(out, ctx, path, true)
		end
		copy(out, "ds.links.copy_path", path)
	elseif kind == "ambiguous" then
		for _, c in r.candidates or {} do
			local candidate: api.Resolution = {
				kind = if c.dir then "workspace_dir" elseif c.outside then "outside_file" else "workspace_file",
				path = c.path,
				line = r.line,
				column = r.column,
				end_line = r.end_line,
			}
			if c.dir and c.outside then
				-- (A folder outside the chat's: shown in Finder on this Mac, else
				-- where it is said.)
				table.insert(out, item(`{(string.gsub(c.path, "/+$", ""))}/`, "folder", function()
					if here then
						act({ kind = "outside_file", path = c.path }, ctx, { alt = true }, raw)
					else
						ds.toast.show { title = ui.t("chat.links.folder_here", { name = c.path }), tone = "neutral" }
					end
				end))
			elseif c.dir then
				table.insert(out, item(`{(string.gsub(c.path, "/+$", ""))}/`, "folder", function()
					act(candidate, ctx, nil, raw)
				end))
			else
				table.insert(out, item(with_line(c.path, r), "document", function()
					act(candidate, ctx, nil, raw)
				end))
			end
		end
		if #out > 0 then
			table.insert(out, { separator = true })
		end
		copy(out, "chat.links.menu.copy_written", raw)
	elseif kind == "missing" then
		-- (A name to look for in the Files pane, if the panel can.)
		if Find.available(ctx, host) and Find.query(raw) ~= "" then
			table.insert(out, item(ui.t("chat.links.menu.find"), "search", function()
				Find.run(ctx, raw, host)
			end))
		end
		copy(out, "chat.links.menu.copy_written", raw)
	elseif kind == "chat" and r.chat then
		return M.chat(r.chat.id, do_(nil))
	elseif kind == "web" and r.url then
		return Links.other(r.url, function()
			act(r, ctx, nil, raw)
		end)
	else
		-- (A missing file, a link that isn't one: its words to copy.)
		copy(out, "chat.links.menu.copy_written", raw)
	end
	return out
end

return M
