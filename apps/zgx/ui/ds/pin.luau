-- A control held in one of its faces, for the styleguide's state grids: its
-- hover or pressed look shown at rest, so every state of a piece can stand
-- side by side. A recipe made with `pin.variants` takes a `pin` axis
-- ("hover", "pressed", "focus") that lays the recipe's own `hover`, `active`
-- or `focus` styles
-- over its rest, whichever tone, size or compound chose them: nothing is
-- written twice, so a pinned face is always the real one.
--
--   local recipe = pin.variants { base = …, variants = { tone = { … } }, compound = { … } }
--   p.variants = recipe { tone = props.tone, pin = props.pin }
--
-- For display only: the app never pins a control.

export type Pin = "hover" | "pressed" | "focus"

local M = {}

-- The pinned axis's options, and the interaction style each lays over rest.
local FACES: { [string]: string } = { hover = "hover", pressed = "active", focus = "focus" }

-- A compound entry: `when`'s conditions, `pin`, and `styles` at rest.
local function entry(when: { [string]: any }, face: string, styles: { [string]: any }): { [string]: any }
	local e = table.clone(when)
	e.pin = face
	for k, v in styles do
		e[k] = v
	end
	return e
end

-- `ui.variants(def)`, with a `pin` axis made from the def's own hover and
-- active styles: the base's, each option's, each compound's.
function M.variants(def: { [string]: any }): any
	local d = table.clone(def)
	local variants = table.clone(d.variants or {})
	local compound = table.clone(d.compound or {})
	variants.pin = { none = {}, hover = {}, pressed = {}, focus = {} }
	for face, key in FACES do
		if d.base and d.base[key] then
			table.insert(compound, entry({}, face, d.base[key]))
		end
		for axis, options in (d.variants or {}) :: { [string]: any } do
			for option, styles in options :: { [any]: any } do
				if type(styles) == "table" and styles[key] then
					table.insert(compound, entry({ [axis] = option }, face, styles[key]))
				end
			end
		end
		for _, c in (d.compound or {}) :: { any } do
			if c[key] then
				local when: { [string]: any } = {}
				for k, v in c :: { [string]: any } do
					if (d.variants or {})[k] ~= nil then
						when[k] = v
					end
				end
				table.insert(compound, entry(when, face, c[key]))
			end
		end
	end
	d.variants = variants
	d.compound = compound
	d.defaults = table.clone(d.defaults or {})
	d.defaults.pin = "none"
	return ui.variants(d)
end

return M
