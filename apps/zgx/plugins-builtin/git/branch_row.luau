--!strict

local Tooltip = require("@ds/tooltip")
local Badge = require("@ds/badge")
local Text = require("@ds/text") :: any

return function(zeron: any, Repo: any)
	local heard = ui.state("git.branch_totals", {} :: { [string]: any })

	return function(): Node
		local branch = zeron.live("panel_branch")
		local panel = zeron.context("panel")
		local first = branch()
		local session = first and first.session
		if type(session) ~= "string" then
			return ui.div {}
		end
		local function slot_of(b: any): string?
			return if b and b.cwd then `{b.session}|{b.cwd}` else nil
		end
		local asked: string? = nil
		ui.effect(function()
			local b = branch()
			if type(b) ~= "table" or not b.cwd or (b.branch or "") == "" then
				return
			end
			local record = zeron.context_of("session", b.session)
			local key = `{b.session}|{b.cwd}|{b.branch}|{b.device or ""}|{record.status or ""}`
			if key == asked then
				return
			end
			asked = key
			local slot = slot_of(b) :: string
			zeron.service(b.device):call("branch_totals", { cwd = b.cwd }, { timeout = 60 }):after(function(t: any)
				if asked ~= key then
					return
				end
				local now = table.clone(heard:peek())
				now[slot] = if type(t) == "table" and t.adds then { adds = t.adds, dels = t.dels or 0 } else false
				heard:set(now)
			end, function(err: any)
				print(`git: branch totals: {err}`)
			end)
		end)
		local function totals(): { adds: number, dels: number }?
			local slot = slot_of(branch())
			local t = if slot then heard:get()[slot] else nil
			if type(t) ~= "table" or t.adds + t.dels == 0 then
				return nil
			end
			return t
		end
		return ui.show(function(): boolean
			return totals() ~= nil
		end, Badge.Tag {
			id = "git-branch-totals",
			label = function(): string
				local t = totals() or { adds = 0, dels = 0 }
				return zeron.s("home.diff_label", { adds = t.adds, dels = t.dels })
			end,
			tooltip = Tooltip { zeron.t("home.branch_changes") },
			on_click = function()
				if panel then
					Repo.open_tab(panel, session, "changes", "branch")
				end
			end,
			parts = {
				Text {
					function(): string
						local t = totals()
						return if t then `+{t.adds}` else ""
					end,
					style = "mono_small",
					literal = true,
					tabular = true,
					color = "$zeron.diff.added",
				},
				Text {
					function(): string
						local t = totals()
						return if t then `−{t.dels}` else ""
					end,
					style = "mono_small",
					literal = true,
					tabular = true,
					color = "$zeron.diff.removed",
				},
			},
		})
	end
end
