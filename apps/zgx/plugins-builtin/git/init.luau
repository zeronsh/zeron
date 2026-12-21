--!strict

local zeron = require("./zeron")("git")
local PanelHome = require("@ds/panel_home")
local Repo = require("./repo")(zeron)
local words = require("./words")(zeron)
local View = require("./view")(zeron, Repo, words)

zeron.tab(Repo.KINDS.changes, function(tab: any): Node
	return View { tab = tab, view = "changes", panel = zeron.context("panel") }
end)
zeron.tab(Repo.KINDS.history, function(tab: any): Node
	return View { tab = tab, view = "history", panel = zeron.context("panel") }
end)
zeron.tab(Repo.KINDS.commit, function(tab: any): Node
	return View { tab = tab, view = "commit", panel = zeron.context("panel") }
end)
zeron.tab("git", function(tab: any): Node
	return View { tab = tab, view = if tab.data and tab.data.view == "history" then "history" else "changes", panel = zeron.context("panel") }
end)

zeron.place {
	at = "hook:panel.empty",
	after = function(): Node
		local session = zeron.context("session")
		local panel = zeron.context("panel")
		if not session or not panel then
			return ui.div {}
		end
		local key = zeron.live("panel_key")
		local now = key()
		local seen = if type(now) == "table" then now.n else nil
		ui.effect(function()
			local k = key()
			if type(k) ~= "table" or k.n == seen then
				return
			end
			seen = k.n
			local letter = string.upper(tostring(k.key or ""))
			if letter == "C" or letter == "H" then
				ui.after(0, function()
					Repo.open_tab(panel, session.id, if letter == "H" then "history" else "changes")
				end)
			end
		end)
		local function row(id: string, icon: string, label: () -> string, view: string, letter: string): Node
			return PanelHome.Choice {
				id = id,
				icon = icon :: any,
				label = label :: any,
				key = letter,
				on_click = function()
					Repo.open_tab(panel, session.id, view)
				end,
			}
		end
		return ui.column {
			id = "git-empty-rows",
			w_full = true,
			gap = "$zeron.list.gap",
			row("git-open-changes", "file-diff", zeron.t("empty_page.changes"), "changes", "C"),
			row("git-open-history", "git-commit", zeron.t("empty_page.history"), "history", "H"),
		}
	end,
}

zeron.place {
	at = "slot:zeron.panel.branch",
	after = require("./branch_row")(zeron, Repo),
}

do
	local was: { [string]: string } = {}
	local function new(s: any): boolean
		local made = tonumber(s.created)
		if not made then
			return false
		end
		if made > 1e12 then
			made /= 1000
		end
		return os.time() - made < 60
	end
	ui.effect(function()
		local sessions = zeron.sessions()
		for id, s in sessions do
			local status = s.status or ""
			local before = was[id]
			was[id] = status
			local started = status == "working" and before ~= "working" and (before ~= nil or new(s))
			if started and type(s.cwd) == "string" and s.cwd ~= "" then
				zeron.service(s.device):call("turn_start", { cwd = s.cwd, chat = id }, { timeout = 120 }):after(nil, function(err: any)
					print(`git: turn_start for {id}: {err}`)
				end)
			end
		end
	end)
end
