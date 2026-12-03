export type Pref = {
	get: (self: Pref) -> boolean,
	peek: (self: Pref) -> boolean,
}

local system = ui.prefers :: any

return {
	reduced_motion = system.reduced_motion :: Pref,
	more_contrast = system.more_contrast :: Pref,
	reduced_transparency = system.reduced_transparency :: Pref,
}
