--!nocheck
-- Lane 21 editor extension: Figma import and paste (reports/CONTRACT-01.md).
--   Ctrl+P  Import Figma file…, Paste from Figma, Figma import report
--   Ctrl+V  takes Figma layers when Figma's data is on the clipboard (else the editor's paste)
--   Ctrl+Shift+V  Paste from Figma, falling back to SVG text or a picture
--   Properties  the selected layer's Figma id and the import report
local ui = require("../pointer").ui
local Flow = require("../fig_flow")

local function figmaId(id: string): string?
	local a, b = string.match(id, "^f(%d+)_(%d+)$")
	if not a then
		a, b = string.match(id, "%-f(%d+)_(%d+)$")
	end
	return if a then a .. ":" .. b else nil
end

-- The selected layer's Figma metadata, read through source.node (ids change
-- on paste; metadata.figma keeps the Figma layer id).
local meta = ui.state("lab.figma.meta", { id = "", m = false } :: any)
local asked = ""
local function figmaMeta(source: any, id: string): any?
	local cur = meta:get()
	if cur.id == id then
		return cur.m or nil
	end
	if asked ~= id and type(source.node) == "function" then
		asked = id
		source.node(id, function(info: any?)
			local md = info and info.node and info.node.metadata
			meta:set({ id = id, m = if type(md) == "table" and md.type == "figma" then md else false })
		end)
	end
	return nil
end

local function row(L, Look, label: string, value: string, tone: any?)
	return ui.row {
		w_full = true,
		gap = 8,
		items = "center",
		ui.text { label, text_size = 12, color = L.muted, font = Look.UI, shrink = 0, w = 72 },
		ui.text { value, text_size = 12, color = tone or L.fg, font = Look.UI, grow = 1, min_w = 0, truncate = true },
	}
end

return {
	id = "21-figma",
	actions = function(ctx, add)
		add({ section = "Insert", label = "Import Figma file…", icon = "folder", run = function()
			Flow.pick(ctx.source, ctx.toast)
		end })
		add({ section = "Edit", label = "Paste from Figma", icon = "copy", keys = { "Ctrl", "Shift", "V" }, run = function()
			Flow.paste(ctx, true)
		end })
		add({ section = "Review", label = "Figma import report", icon = "info", run = function()
			Flow.report(ctx.source, ctx.toast)
		end })
	end,
	key = function(ctx, k): boolean
		if k.editing or not k.cmd or k.alt then
			return false
		end
		if k.key ~= "v" and k.key ~= "V" then
			return false
		end
		if k.shift then
			Flow.paste(ctx, true)
			return true
		end
		local html = Flow.clip_html()
		if Flow.is_figma(html) then
			Flow.paste(ctx, false, html)
			return true
		end
		return false
	end,
	inspector = function(ctx, ids)
		if #ids ~= 1 then
			return nil
		end
		local md = figmaMeta(ctx.source, ids[1])
		local fid = if md and type(md.figma) == "string" then md.figma else figmaId(ids[1])
		if not fid then
			return nil
		end
		local L, Kit, Look = ctx.L, ctx.Kit, ctx.Look
		local rows = { row(L, Look, "Layer", fid) }
		if md and type(md.component) == "string" then
			table.insert(rows, row(L, Look, "Component", md.component, L.component))
		end
		if md and md.unresolved then
			table.insert(rows, row(L, Look, "Status", "Component not in this file", L.danger))
		end
		return ui.div {
			id = "figma-inspector",
			w_full = true,
			Kit.section(L, "Figma", {
				Kit.icon_btn(L, { id = "figma-report-open", icon = "info", label = "Figma import report", on_click = function()
					Flow.report(ctx.source, ctx.toast)
				end }),
			}, rows),
		}
	end,
}
