local function kinds(text: string): string
	local out = {}
	for _, b in ui.markdown(text) do
		local t = b.t
		if t == "p" and (b.s == nil or #b.s == 0) then
			t = "p(empty)"
		end
		table.insert(out, t)
	end
	return table.concat(out, ",")
end

ui.state("under_words", kinds("Here it is:\n![shot](a.png)"))
ui.state("two_lines", kinds("![a](a.png)\n![b](b.png)"))
ui.state("alone", kinds("![a](a.png)\n\nAfter."))

return ui.column {}
