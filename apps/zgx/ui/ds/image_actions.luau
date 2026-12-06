-- What can be done with a picture on disk, from a reply or the lightbox:
-- copy it (`image.copy`, decoded off the main thread by the host), copy its
-- path, show it in the file manager. Where the host has none (the gallery
-- under `zgx run`), nothing happens.

local locale = require("@self/locale")
local toast = require("@self/toast")

local M = {}

function M.copy_image(path: string)
	local ok, promise = pcall(ui.call, "image.copy", { path = path })
	if ok and promise then
		promise:after(function()
			toast.show { title = locale.s("ds.lightbox.image_copied"), tone = "success" }
		end, function(err: any)
			toast.show { title = locale.s("ds.lightbox.copy_failed"), body = tostring(err), tone = "danger" }
		end)
	end
end

function M.copy_path(path: string)
	ui.clipboard.write(path)
	toast.show { title = locale.s("ds.lightbox.path_copied"), tone = "success" }
end

function M.reveal(path: string)
	local ok, promise = pcall(ui.call, "image.reveal", { path = path })
	if ok and promise then
		promise:after(nil, function(err: any)
			toast.show { title = locale.s("ds.lightbox.reveal_failed", { platform = locale.platform() }), body = tostring(err), tone = "danger" }
		end)
	end
end

return M
