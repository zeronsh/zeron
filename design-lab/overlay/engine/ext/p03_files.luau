-- Lane 03 Files: the service calls of engine/file_link.luau (reports/03-contract.md).
return {
	id = "03-files",
	install = function(env)
		require("../file_link").install(env)
	end,
}
