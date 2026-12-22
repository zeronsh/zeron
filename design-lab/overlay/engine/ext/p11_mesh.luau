--!strict
-- Lane 11: gives the HTML export's mesh layers (engine/mesh_html.luau) the
-- service's helpers, so drawing them can yield between parts
-- (`zeron.sleep(0):await()` inside a service task) instead of running past
-- the 2 s slice.
return {
	id = "11-mesh",
	install = function(env: any)
		require("../mesh_html").use(env.zeron)
	end,
}
