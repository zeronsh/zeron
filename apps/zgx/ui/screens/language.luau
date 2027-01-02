local M = {}

export type Language = { value: string, label: Message }

M.LANGUAGES = {
	{ value = "system", label = ui.t("language.system") },
	{ value = "en", label = ui.t("language.en") },
	{ value = "zh-Hans", label = ui.t("language.zh_hans") },
	{ value = "fr", label = ui.t("language.fr") },
} :: { Language }

M.chosen = ui.persist("settings_language", "system")

local shown = ui.shared("zeron.locale", "en")

ui.effect(function()
	local v = M.chosen:get()
	ui.locale:set(if v == "system" then nil else v)
	if v ~= "system" then
		shown:set(v)
		return
	end
	ui.after(0, function()
		if M.chosen:peek() == "system" then
			shown:set(ui.locale.current)
		end
	end)
end)

ui.effect(function()
	local words = {
		one = ui.t("engine.quit.working", { n = 1 }):get(),
		other = ui.t("engine.quit.working", { n = 999999 }):get(),
		detail = ui.t("engine.quit.detail"):get(),
		keep = ui.t("engine.quit.keep"):get(),
		stop = ui.t("engine.quit.stop"):get(),
	}
	pcall(ui.invoke, "app.quit_words", words)
end)

function M.options(): { { value: string, label: string } }
	local out = {}
	for _, l in M.LANGUAGES do
		table.insert(out, { value = l.value, label = l.label:get() })
	end
	return out
end

return M
