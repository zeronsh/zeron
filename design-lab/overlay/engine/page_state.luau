--!nonstrict
-- (lane 02) The window's current page per Design, held in the service for
-- commits (new roots land on it) and agents (Pages() isActive). The stored
-- copy is kv "pageview:<did>" = { current, views = { [page] = { camera,
-- selection } } }; it is view state: never undone, never exported.
local M = {}

M.current = {} :: { [string]: string }

function M.key(did: string): string
	return "pageview:" .. did
end

return M
