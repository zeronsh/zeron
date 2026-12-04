
local M = {}

export type Source = "href" | "code" | "tool"
export type Candidate = { id: string, text: string, source: Source }
export type Resolution = {
	kind: string,
	path: string?,
	line: number?,
	column: number?,
	end_line: number?,
	how: string?,
	chat: { id: string, workspace: string? }?,
	url: string?,
	loopback_port: number?,
	candidates: { { path: string, outside: boolean, dir: boolean? } }?,
	pending: boolean?,
}

function M.resolve(ctx: any, candidates: { Candidate }): any
	return ui.call("links.resolve", {
		ctx = {
			owner = ctx.owner,
			device = ctx.device,
			root = ctx.root,
			base_dir = ctx.base_dir,
			doc = ctx.doc,
			agent_cmds = ctx.agent_cmds,
		},
		candidates = candidates,
	})
end

function M.open_chat(url: string): any
	return ui.call("links.open_chat", { url = url })
end

return M
