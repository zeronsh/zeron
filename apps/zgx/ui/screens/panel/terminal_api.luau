-- A terminal tab's host (src/terminal.rs) and zgx's terminal, behind one module so tests can stand in for both (ui/panel_fixture.luau).

local M = {}

function M.start(target: any): any
	return ui.call("terminal.start", { target = target })
end

function M.claimed(claim: string): any
	return ui.call("terminal.claimed", { claim = claim })
end

function M.command(id: string, device: string?): any
	return ui.call("terminal.command", { id = id, device = device })
end

function M.status(id: string, device: string?): any
	return ui.call("terminal.status", { id = id, device = device })
end

function M.close(id: string, device: string?): any
	return ui.call("terminal.close", { id = id, device = device })
end

function M.write(id: string, device: string?, text: string): any
	return ui.call("terminal.write", { id = id, device = device, text = text })
end

function M.term(key: string, options: any?): any
	if options then
		return (ui :: any).term(key, options)
	end
	return (ui :: any).term(key)
end

function M.view(props: any): Node
	return (ui :: any).terminal(props)
end

return M
