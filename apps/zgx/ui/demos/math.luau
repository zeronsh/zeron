local ds = require("@ds")
local math_ = require("@ds/math")

local SAMPLES = {
	{ tex = "e^{i\\pi} + 1 = 0", display = false },
	{ tex = "\\frac{-b \\pm \\sqrt{b^2 - 4ac}}{2a}", display = true },
	{ tex = "\\sum_{n=1}^{\\infty} \\frac{1}{n^2} = \\frac{\\pi^2}{6}", display = true },
	{ tex = "\\int_0^1 x^2 \\, dx = \\left[ \\frac{x^3}{3} \\right]_0^1", display = true },
	{ tex = "\\begin{pmatrix} a & b \\\\ c & d \\end{pmatrix}^{-1} = \\frac{1}{ad - bc} \\begin{pmatrix} d & -b \\\\ -c & a \\end{pmatrix}", display = true },
	{ tex = "\\mathbb{R}^n \\to \\mathcal{L}(V, W), \\quad \\alpha \\le \\beta", display = false },
	{ tex = "x + \\nosuchcommand{y}", display = true },
}

-- TeX as its source, where it can't be set (or math is off).
local function source(tex: string): Node
	-- (A function: a string would read its braces as states to fill in.)
	return ds.Text {
		function(): string
			return tex
		end,
		wrap = true,
		style = "mono",
		tone = "secondary",
	}
end

-- A sample: a display formula as a reply's ```math block shows it
-- (Math.Display: the formula, or with math off or TeX it can't set, the
-- code), an inline one as Math sets it in a line.
local function sample(s: { tex: string, display: boolean }): Node
	local shown: Node
	if s.display then
		shown = math_.Display(s.tex, function(): Node
			return source(s.tex)
		end)
	else
		shown = math_.Math { tex = s.tex, display = false } or source(s.tex)
	end
	return ui.column {
		w_full = true,
		gap = "$space.2",
		ds.Hint { if s.display then "Display" else "Inline" },
		shown,
	}
end

local function samples(): Node
	local list: { Node } = {}
	for _, s in SAMPLES do
		table.insert(list, sample(s))
	end
	return ui.column { w_full = true, gap = "$space.5", table.unpack(list) }
end

local face_options: { any } = {}
for _, f in math_.FACES do
	table.insert(face_options, { value = f.value, label = f.label })
end
local size_options: { any } = {}
for _, n in math_.SIZES do
	table.insert(size_options, { value = n, label = `{n}%` })
end

return {
	id = "math",
	title = "Math",
	about = "LaTeX in replies, set by the shipping app's layout over its bundled math faces, in the text's ink. TeX that can't be set shows as its source.",
	demo = function(): Node
		return ui.column {
			w_full = true,
			gap = "$space.6",
			ui.row {
				gap = "$space.3",
				items = "center",
				flex_wrap = true,
				ds.Select { value = math_.face, name = "Math font", size = "sm", width = "md", options = face_options },
				ds.Select { value = math_.size, name = "Math size", size = "sm", width = "sm", options = size_options },
				-- Settings → Appearance's own switch: off, a reply's math
				-- shows as its code.
				ui.row {
					gap = "$space.2",
					items = "center",
					ds.Switch { value = math_.render, label = "Render math" },
					ds.Text { "Render math", style = "caption", tone = "secondary" },
				},
			},
			samples(),
		}
	end,
}
