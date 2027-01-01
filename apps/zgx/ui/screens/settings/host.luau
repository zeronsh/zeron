-- Settings' calls to the host (src/settings.rs, src/auth.rs, src/agents.rs), through one place, so a fixture can answer them as the host would (ui/settings_stub.l

local M = {}
M.wake_recovery = ui.shared("platform", ""):peek() == "macos"

function M.call(name: string, arg: any?): any
	return ui.call(name, arg)
end

function M.invoke(name: string, arg: any?)
	ui.invoke(name, arg)
end

function M.open_files(opts: FilePickerOptions): Promise<{ File }>
	return ui.open_files(opts)
end

return M
