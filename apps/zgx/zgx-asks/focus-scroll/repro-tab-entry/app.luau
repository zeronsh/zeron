local rows = {}
for i = 1, 60 do
	table.insert(rows, { id = `r{i}`, h = if i % 2 == 0 then 174 else 92 })
end
local data = ui.state("rows", rows)
local offset = ui.state("offset", 0)
return ui.column {
	w = 960,
	h = 700,
	ui.list {
		id = "list",
		w = 960,
		h = 614,
		data = data,
		key = function(r)
			return r.id
		end,
		measured = true,
		height = 96,
		overscan = 3,
		offset = offset,
		row = function(r)
			return ui.column { h = r.h, if r.h == 174 then ui.button { w = 300, h = 26, r.id } else ui.text { r.id } }
		end,
	},
	ui.input { id = "composer", w = 600, h = 22, value = "" },
}
