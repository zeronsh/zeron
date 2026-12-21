--!strict

local zeron = require("./zeron")("github")
local Badge = require("./badge")
local CardRow = require("./card_row")
local pulls = require("./pulls")(zeron)
local watch = require("./watch")(zeron, pulls)
local Viewer = require("./viewer")(zeron, pulls)
local Board = require("./board")(zeron, pulls, Viewer)
require("./notices")(zeron, watch)

zeron.place {
	at = ".session-title",
	after = function(): Node
		local id = zeron.need("session").id
		local show_pr = zeron.live("sidebar_show_pr")
		local pr = watch.pr(id)
		local panel = zeron.context("panel")
		return ui.show(function(): boolean
			return show_pr() ~= false and pr() ~= nil
		end, Badge {
			words = zeron,
			pr = pr,
			on_open = function()
				local now = pr()
				if now and panel then
					zeron.open({ session = id })
					panel.open_tab {
						kind = "github-pr",
						title = if now.title and now.title ~= "" then now.title else `#{now.number}`,
						icon = "pull-request",
						data = { url = now.url, number = now.number, session = id },
					}
				end
			end,
		})
	end,
}

zeron.place {
	at = ".session-card-end",
	after = function(): Node
		local pr = watch.pr(zeron.need("session").id)
		return ui.show(function(): boolean
			return pr() ~= nil
		end, CardRow(pr))
	end,
}

local GitSlot = require("./git_slot")(zeron, watch)
zeron.place {
	at = "slot:git.branch",
	after = GitSlot.build,
}

require("./git_history")(zeron, pulls)

zeron.place {
	at = "slot:zeron.panel.details",
	after = require("./panel_row")(zeron, watch),
}

zeron.tab("github-pr", function(tab: any): Node
	return Viewer { tab = tab }
end)

zeron.page {
	id = "pulls",
	title = zeron.t("page.pulls"),
	icon = "pull-request",
	build = function(page: any): Node
		return Board { page = page, panel = zeron.context("panel") }
	end,
}
