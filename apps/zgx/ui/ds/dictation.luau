local M = {}

export type Press = {
	on_press: () -> (),
	on_release: () -> (),
	on_click: () -> (),
	on_key: (e: any) -> boolean,
	on_key_up: (e: any) -> boolean,
}

export type Binding = {
	enabled: () -> boolean,
	editor: any,
	dictating: any,
	press: Press,
	cancel: () -> (),
	on_focus: () -> (),
	on_blur: () -> (),
	on_change: () -> (),
	on_caret: () -> (),
	on_key: (e: any) -> boolean,
	on_key_up: (e: any) -> boolean,
	on_send_press: () -> (),
	before_send: () -> boolean,
	send: (() -> ())?,
}

export type Provider = (value: State<string>, blocked: () -> boolean) -> Binding

local provider: Provider? = nil

function M.provide(fn: Provider)
	provider = fn
end

function M.provided(): boolean
	return provider ~= nil
end

function M.bind(value: State<string>, blocked: () -> boolean): Binding?
	return if provider then provider(value, blocked) else nil
end

return M
