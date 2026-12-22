--!nonstrict
-- Service side of lane 17 (Generation): the window's "generation" call. Every
-- action takes the Design's lock itself where it edits, so this is served
-- safe (never wrapped in the per-design exclusive again).
return {
	id = "17-generation",
	install = function(env)
		local Library = require("../library")
		local gen = assert(Library.generation, "Library.install must run first")
		env.serve("generation", function(args)
			return gen.action(args, nil, "user")
		end, true)
	end,
}
