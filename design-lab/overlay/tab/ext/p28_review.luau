--!nonstrict
-- Lane 28: review links in the palette (keyboard access to every panel
-- action that has no field) and the review link panel under Properties
-- when nothing is selected. The full panel also sits in the Prototype
-- panel's Review section (parity/p28_review_sharing.py).
local Panel = require("../review_link")
local Toast = require("../toast")
local ui = require("../pointer").ui

local function publish(ctx, force: boolean)
	Panel.call("share_publish", { did = ctx.source.did, force = force }, function(r)
		if type(r) ~= "table" then
			return
		end
		if r.needsConfirm then
			pcall(Toast.show, {
				title = tostring(r.deps and r.deps.missing or 0) .. " resources missing",
				tone = "danger",
				action = { label = "Publish anyway", run = function() publish(ctx, true) end },
			})
		elseif r.n then
			ctx.toast("Revision " .. r.n .. " published", nil, "success")
		end
	end, "Publish")
end

return {
	id = "28-review",
	actions = function(ctx, add)
		add({ section = "Review", label = "Publish review revision", icon = "cloud", run = function() publish(ctx, false) end })
		add({ section = "Review", label = "Copy review server command", icon = "copy", run = function()
			if pcall(ui.clipboard.write, Panel.START) then
				ctx.toast("Command copied", Panel.START, "success")
			end
		end })
		add({ section = "Review", label = "Undo review access change", icon = "undo", run = function()
			Panel.call("share_undo", { did = ctx.source.did }, function(r)
				ctx.toast(if r and r.undone then "Undid " .. string.lower(r.label or "change") else "Nothing to undo")
			end, "Undo")
		end })
		add({ section = "Review", label = "Stop sharing review link", icon = "lock", run = function()
			Panel.call("share_stop", { did = ctx.source.did }, function()
				ctx.toast("Review link stopped", "Every link and session ended")
			end, "Stop sharing")
		end })
	end,
	inspector = function(ctx, ids)
		if #ids ~= 0 or not ctx.source.did then
			return nil
		end
		return ctx.Kit.section(ctx.L, "Review", nil, { Panel.Panel({ L = ctx.L, source = ctx.source }) })
	end,
}
