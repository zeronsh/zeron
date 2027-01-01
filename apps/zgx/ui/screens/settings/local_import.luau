-- Settings → Account's local workspace import: merges signed-out sessions and projects from profiles/local into the signed-in account via LocalImportStatus / ImportLocalWorkspace.

local host = require("@app/screens/settings/host")
local ds = require("@ds")
local toast = require("@ds/toast")
local store = require("@app/screens/settings/store")

local M = {}

export type Status = {
	available_chats: number,
	available_spaces: number,
	imported_before: boolean,
}

M.status = ui.state("settings_local_import_status", nil :: Status?)
M.importing = ui.state("settings_local_import_busy", false)

local asked = 0
function M.load()
	asked += 1
	local mine = asked
	host.call("account.local_import_status"):after(function(answer: any)
		if mine ~= asked then
			return
		end
		if type(answer) ~= "table" and type(answer) ~= "userdata" then
			M.status:set(nil)
			return
		end
		M.status:set({
			available_chats = tonumber(answer.availableChats) or 0,
			available_spaces = tonumber(answer.availableSpaces) or 0,
			imported_before = answer.importedBefore == true,
		})
	end, function()
		if mine == asked then
			M.status:set(nil)
		end
	end)
end

local function count_line(chats: number, spaces: number): string
	if chats > 0 and spaces > 0 then
		return ui.t("settings.profile.local_import.available_both", { chats = chats, spaces = spaces }):get()
	elseif chats > 0 then
		return ui.t("settings.profile.local_import.available_chats", { chats = chats }):get()
	end
	return ui.t("settings.profile.local_import.available_spaces", { spaces = spaces }):get()
end

local function import_now()
	if M.importing:peek() then
		return
	end
	M.importing:set(true)
	host.call("account.import_local"):after(function(summary: any)
		M.importing:set(false)
		local chats = if summary then tonumber(summary.importedChats) or 0 else 0
		local spaces = if summary then tonumber(summary.importedSpaces) or 0 else 0
		local errs = if summary and summary.errors then #summary.errors else 0
		if errs > 0 then
			toast.show {
				title = ui.t("settings.profile.local_import.partial_title"):get(),
				body = ui.t("settings.profile.local_import.partial_body", { count = errs }):get(),
				tone = "danger",
			}
		else
			toast.show {
				title = ui.t("settings.profile.local_import.done_title"):get(),
				body = ui.t("settings.profile.local_import.done_body", { chats = chats, spaces = spaces }):get(),
				tone = "success",
			}
		end
		M.load()
	end, function(err: any)
		M.importing:set(false)
		local word = if type(err) == "table" or type(err) == "userdata" then err.message else tostring(err)
		toast.show {
			title = ui.t("settings.profile.local_import.failed_title"):get(),
			body = store.says(word),
			tone = "danger",
		}
		M.load()
	end)
end

function M.section(): Node
	return ui.show(function(): boolean
		local s = M.status:get()
		return s ~= nil and (s.available_chats > 0 or s.available_spaces > 0)
	end, ds.Settings.Section {
		title = ui.t("settings.profile.local_import.label"),
		description = ui.t("settings.profile.local_import.description"),
		ds.Settings.Group {
			ds.Settings.Row {
				icon = "folder-with-files",
				label = function(): string
					local s = M.status:get()
					if not s then
						return ""
					end
					return count_line(s.available_chats, s.available_spaces)
				end,
				description = ui.t("settings.profile.local_import.row_description"),
				truncate = true,
				control = ds.Button {
					function(): string
						return if M.importing:get()
							then ui.t("settings.profile.local_import.busy"):get()
							else ui.t("settings.profile.local_import.action"):get()
					end,
					tone = "secondary",
					size = "sm",
					busy = function(): boolean
						return M.importing:get()
					end,
					on_click = import_now,
				},
			},
		},
	})
end

return M
