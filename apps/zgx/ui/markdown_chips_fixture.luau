-- ds/markdown's links as a plugin's VM has them (no callbacks from the
-- page) and as a page that names chats and files has them: the same words
-- twice, `plain` with none, `titled` with `link_chip` saying a chat's title
-- now (`rename` changes it) and that one isn't listed (`c9`). `code_old`:
-- inline code with an `open` and no `code` (a path's words make it a link as
-- they always did), `code_new`: with `code`, a link only when it says so
-- (`code_calls`: the words asked, one call each; `code_settle` ends the text).

ui.theme.strict("warn")
local ds = require("@ds")
ds.setup()
local Markdown = require("@ds/markdown")

local TEXT = "A [the chat](zeron-chat:c1), [lost](zeron-chat:c9), [file](src/a.rs), `src/a.rs` and [web](https://example.com)."

local title = ui.state("chips_title", "Chat one")

-- How the chip of a chat listed, one gone and one the page says nothing of
-- is drawn beyond its name.
local look = require("@ds/chat_chip_look") :: any
local function show(l: any): string
	return `{l.color or "-"}|{l.icon}|{l.tint}`
end
ui.state("chips_looks", {
	listed = show(look({ title = "x" })),
	gone = show(look({ unresolved = true })),
	plain = show(look(nil)),
})

ui.command {
	id = "rename",
	title = "Rename the chat",
	run = function()
		title:set("Renamed")
	end,
}

local CODE = "Both `src/a.rs:12` and `self.state` and `Cargo.toml`."
local code_calls = ui.state("code_calls", "")
local code_done = ui.state("code_done", false)
ui.command {
	id = "code_settle",
	title = "The text is written",
	run = function()
		code_done:set(true)
	end,
}

return ui.column {
	id = "reply",
	w_full = true,
	p = "$space.6",
	gap = "$space.4",
	ui.column {
		id = "plain",
		w_full = true,
		Markdown { key = "plain", text = TEXT },
	},
	ui.column {
		id = "titled",
		w_full = true,
		Markdown {
			key = "titled",
			text = TEXT,
			open = function() end,
			link_chip = function(target: string): any
				if target == "zeron-chat:c1" then
					return { chat = { title = title:get() } }
				elseif target == "zeron-chat:c9" then
					return { chat = { unresolved = true } }
				end
				return nil
			end,
		},
	},
	ui.column {
		id = "code_old",
		w_full = true,
		Markdown { key = "code_old", text = CODE, open = function() end },
	},
	ui.column {
		id = "code_new",
		w_full = true,
		Markdown {
			key = "code_new",
			text = CODE,
			open = function() end,
			settled = function(): boolean
				return code_done:get()
			end,
			code = {
				links = function(texts: { string }): any
					code_calls:append(`[{table.concat(texts, ",")}]`)
					return {
						after = function(_: any, ok: (any) -> ())
							ok({ ["src/a.rs:12"] = { kind = "workspace_file", path = "src/a.rs" }, ["Cargo.toml"] = { kind = "missing" }, ["self.state"] = { kind = "not_link" } })
						end,
					}
				end,
			},
		},
	},
}
