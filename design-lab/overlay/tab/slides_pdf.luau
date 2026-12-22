--!nonstrict
-- The slides PDF's pure parts (lane 23, audit 154): page labels and a
-- raster PDF written page by page in the order given, through tab/pdf.luau.
-- tab/slides.luau supplies the drawing; tests supply fakes.
local M = {}

-- Page labels: the slide numbers of the whole deck, so "Selected" keeps
-- the numbers the audience saw.
function M.labels(picked: { any }): { string }
	local out = {}
	for _, r in picked do
		table.insert(out, tostring(r.number or r.index or #out + 1))
	end
	return out
end

-- Writes `pages` ({ id, w, h }) as a raster PDF in the order given.
-- io = { write(data, first) -> promise?, render(id) -> (jpeg_b64, px_w, px_h)
--        | nil, appended?(id) -> { draw, opts } }  (tab/pdf.luau underneath)
function M.write_pdf(pages: { any }, io: any): number
	local Pdf = io.Pdf or require("./pdf")
	local pdf = Pdf.new(io.write)
	for k, pg in pages do
		if io.progress then
			io.progress(k, #pages)
		end
		local direct = io.appended and io.appended(pg.id)
		if direct then
			pdf:page_appended(direct.append, direct.px_w, direct.px_h, pg.w, pg.h)
		else
			local jpg, px_w, px_h = io.render(pg.id)
			if type(jpg) ~= "string" then
				error(`{pg.name or pg.id} couldn't be drawn`)
			end
			pdf:page(jpg, px_w, px_h, pg.w, pg.h)
		end
	end
	pdf:finish()
	return #pages
end

return M
