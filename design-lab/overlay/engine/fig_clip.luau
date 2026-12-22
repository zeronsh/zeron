--!nocheck
-- Figma's structured clipboard: text/html with two spans, data-metadata
-- `<!--(figmeta)BASE64 JSON(/figmeta)-->` and data-buffer
-- `<!--(figma)BASE64 fig-kiwi(/figma)-->`. Some hosts escape the comment
-- markers as entities. Returns nil for anything else, so a paste can fall
-- back to SVG or a picture explicitly.
local Codec = require("./fig_codec")
local M = {}

local function unescape(s: string): string
	return (s:gsub("&lt;", "<"):gsub("&gt;", ">"):gsub("&quot;", '"'):gsub("&#x2F;", "/"):gsub("&amp;", "&"))
end

local function between(html: string, open: string, close: string): string?
	local a = html:find(open, 1, true)
	if not a then
		return nil
	end
	local b = html:find(close, a + #open, true)
	if not b then
		return nil
	end
	return html:sub(a + #open, b - 1)
end

function M.is_figma(html: any): boolean
	return type(html) == "string" and (html:find("(figma)", 1, true) ~= nil) and html:find("data-buffer", 1, true) ~= nil
end

-- The fig-kiwi bytes, or nil.
function M.buffer(html: any, yield): string?
	if not M.is_figma(html) then
		return nil
	end
	local text = between(html, "(figma)", "(/figma)")
	if not text then
		text = between(unescape(html), "(figma)", "(/figma)")
	end
	if not text or #text < 16 then
		return nil
	end
	local ok, data = pcall(Codec.decode64, text, yield)
	if not ok or data:sub(1, 8) ~= "fig-kiwi" then
		return nil
	end
	return data
end

-- The metadata table ({fileKey, pasteID, dataType}) when present.
function M.meta(html: any): any?
	if type(html) ~= "string" then
		return nil
	end
	local text = between(html, "(figmeta)", "(/figmeta)") or between(unescape(html), "(figmeta)", "(/figmeta)")
	if not text then
		return nil
	end
	local ok, json = pcall(Codec.decode64, text)
	if not ok then
		return nil
	end
	-- a tiny reader for the flat object Figma writes
	local out = {}
	for k, v in json:gmatch('"([%w_]+)"%s*:%s*"([^"]*)"') do
		out[k] = v
	end
	for k, v in json:gmatch('"([%w_]+)"%s*:%s*(%-?%d+%.?%d*)') do
		out[k] = tonumber(v)
	end
	return out
end

return M
