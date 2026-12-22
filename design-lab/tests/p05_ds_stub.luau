-- (lane 05 tests) A host design-system component (`@ds/<name>`) as an inert
-- stand-in. With every lane applied, the shell loads modules that require
-- them (lane 25's agent_tools_desk: select, switch, text_field), which plain
-- luau can't resolve; pan_ui renders nothing, so any field, or the module
-- called, is a component that returns an empty node. p05_selection_test.py
-- copies this under each name found, in a private fake copy only, with a
-- `.luaurc` alias `ds` pointing there.
local function component(_props: any): any
	return {}
end
return setmetatable({}, {
	__index = function(): any
		return component
	end,
	__call = function(_self: any, props: any): any
		return component(props)
	end,
})
