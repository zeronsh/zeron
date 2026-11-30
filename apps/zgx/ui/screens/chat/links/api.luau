-- The host's link calls (src/links.rs), each a promise (`:after(on_value,
-- on_error)`); tests stub these two functions (ui/chat_fixture.luau).
--
--   api.resolve(ctx, candidates)   `{ [id] = Resolution }` for up to 64
--                                  `{ id, text, source }` (plan §16.1);
--                                  rejected "offline" when the owner's
--                                  device can't be reached
--   api.open_chat(url)             "opened" | "other_workspace" | "unknown" |
--                                  "not_ready": a chat's link opened, here
--                                  in this workspace only
--
-- `ctx` is screens/chat/links/context's; only what the host reads goes.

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
