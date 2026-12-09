
local ds = require("@ds")
local route = require("@app/screens/shell/route")

local M = {}

function M.query(raw: string): string
	local written = string.gsub(string.gsub(raw, "#L%d+.*$", ""), ":%d+[%-:]?%d*$", "")
	written = string.gsub(written, "^zeron%-file:", "")
	return string.match(written, "([^/]+)/*$") or ""
end

function M.available(ctx: any, host: any): boolean
	return host ~= nil and host.find_in_files ~= nil and ctx ~= nil and ctx.in_panel ~= false
end

function M.run(ctx: any, raw: string, host: any)
	local query = M.query(raw)
	if query == "" or not M.available(ctx, host) then
		return
	end
	host.find_in_files(ctx.panel or ctx.owner, query, route.project:peek())
end

local finds: { [string]: { ctx: any, raw: string, host: any } } = {}
local seq = 0
local KEPT = 8

ds.toast.action("chat_links.find", function(token: any)
	local f = finds[tostring(token)]
	if f then
		M.run(f.ctx, f.raw, f.host)
	end
end)

function M.missing(ctx: any, raw: string, host: any, title: any?)
	local action = nil
	if M.available(ctx, host) and M.query(raw) ~= "" then
		seq += 1
		finds[tostring(seq)] = { ctx = ctx, raw = raw, host = host }
		finds[tostring(seq - KEPT)] = nil
		action = { label = ui.t("chat.links.find"), run = "chat_links.find", value = tostring(seq) }
	end
	ds.toast.show { title = title or ui.t("chat.links.not_found", { name = raw }), tone = "warning", action = action }
end

return M
