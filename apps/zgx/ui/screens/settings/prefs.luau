-- This Mac's preferences, as Settings sets them, kept across launches: the shipping app's device-local ones (crates/ui settings.rs, ui-settings.json), read by wha

local PrivateText = require("@ds/private_text")
local host = require("@app/screens/settings/host")

local M = {}

M.send_with = ui.persist("settings_send_with", "enter")
M.dictation = ui.persist("settings_dictation", false)
M.dictation_input = ui.persist("settings_dictation_input", "system")
M.dictation_model = ui.persist("settings_dictation_model", "")
M.dictation_upgrade = ui.persist("settings_dictation_upgrade", "")
if M.dictation_model:peek() == "cohere-transcribe-q5" then
	M.dictation_model:set("cohere-transcribe-2-q6")
	if M.dictation:peek() then
		M.dictation_upgrade:set("cohere-transcribe-2-q6")
	end
end
M.dictation_keep = ui.persist("settings_dictation_keep", 300)
M.dictation_clean = ui.persist("settings_dictation_clean", false)
M.dictation_provider = ui.persist("settings_dictation_provider", "local")
M.dictation_keys = ui.persist("settings_dictation_api_keys", {} :: { [string]: string })
M.dictation_cloud_models = ui.persist("settings_dictation_cloud_models", {} :: { [string]: string })
M.dictation_base_urls = ui.persist("settings_dictation_base_urls", {} :: { [string]: string })
M.escape_stops = ui.persist("settings_escape_stops", false)
M.close_panel_with_last_tab = ui.persist("settings_close_panel_with_last_tab", true)
M.compact_transcript = ui.persist("settings_compact_transcript", false)
local compact_shown = ui.shared("chat.compact", false)
ui.effect(function()
	compact_shown:set(M.compact_transcript:get())
end)
M.open_links = ui.persist("settings_open_links", "zeron")
M.hide_emails = PrivateText.hidden

M.autosave = ui.persist("settings_files_autosave", false)
M.autosave_delay = ui.persist("settings_files_autosave_delay", 900)
M.word_wrap = ui.persist("settings_files_word_wrap", false)
M.show_all_files = ui.persist("settings_files_show_all", false)
function M.AUTOSAVE_DELAYS(): { { value: number, label: string } }
	local function ms(n: number): string
		return ui.t("settings.prefs.milliseconds", { n = n }):get()
	end
	local function s(n: string): string
		return ui.t("settings.prefs.seconds", { n = n }):get()
	end
	return {
		{ value = 300, label = ms(300) },
		{ value = 600, label = ms(600) },
		{ value = 900, label = ms(900) },
		{ value = 1500, label = s("1.5") },
		{ value = 3000, label = s("3") },
	}
end

M.code_font_size = ui.persist("settings_code_font_size", 13)
M.CODE_FONT_SIZES = { 11, 12, 13, 14, 15, 16 }

M.CONVERSATION_WIDTH = { min = 560, max = 1200, step = 20 }
M.conversation_width = ui.persist("settings_conversation_width", 660)

M.heavier_text = ui.persist("settings_heavier_text", false)
ui.effect(function()
	pcall(host.invoke, "appearance.set_heavier_text", M.heavier_text:get())
end)

M.sounds = ui.persist("settings_sounds", true)
local each = {
	done = ui.persist("settings_sound_done", true),
	request = ui.persist("settings_sound_request", true),
	attention = ui.persist("settings_sound_attention", true),
}

function M.sound(kind: string): State<boolean>
	return each[kind] or M.sounds
end

function M.chimes(kind: string): boolean
	local one = each[kind]
	return M.sounds:peek() and one ~= nil and one:peek()
end

M.skill_completion = ui.persist("settings_skill_completion", {} :: { [string]: { dollar: boolean?, separate: boolean? } })

export type Completion = { dollar: boolean, separate: boolean }

local function separate_default(harness: string?): boolean
	return harness ~= "codex"
end

function M.completion(harness: string?): Completion
	local one = if harness then M.skill_completion:get()[harness] else nil
	local separate = if one and one.separate ~= nil then one.separate else separate_default(harness)
	return {
		dollar = not (one and one.dollar == false),
		separate = separate,
	}
end

function M.set_completion(harness: string, key: "dollar" | "separate", on: boolean)
	local all = table.clone(M.skill_completion:peek())
	local was = all[harness]
	local one: { dollar: boolean?, separate: boolean? } = { dollar = was and was.dollar, separate = was and was.separate }
	if key == "dollar" then
		one.dollar = if on then nil else false
	else
		one.separate = if on == separate_default(harness) then nil else on
	end
	all[harness] = if one.dollar == nil and one.separate == nil then nil else one
	M.skill_completion:set(all)
end

function M.SEND_WITH(): { { value: string, label: string } }
	return {
		{ value = "enter", label = ui.t("settings.prefs.send_with.enter"):get() },
		{ value = "mod_enter", label = ui.t("settings.prefs.send_with.mod_enter", { key = ui.shortcut_text("cmd+enter") }):get() },
	}
end
function M.OPEN_LINKS(): { { value: string, label: string } }
	return {
		{ value = "zeron", label = "Zeron" },
		{ value = "external", label = ui.t("settings.prefs.default_browser"):get() },
	}
end

return M
