-- ds/markdown's links as a page that knows their owner has them, and as a
-- plugin's VM (no callbacks from the page): one link a block, so a
-- right-click on a block lands on it. The app's opener and panel are stubbed
-- (ds/links): what each is told, and for whom, is `md_calls`.
--
--   plain   no callbacks (a plugin's)
--   lane    `owner = "lane9"`, `open` noting what it's given
--   follow  `owner` a function: `who` says which chat now
--   bare    an address written bare, owner "lane9"
--   spaced, spaced_run   a link that didn't take (a space in its address)
--   sentence, bracketed  an address bare in a sentence, in brackets
--   slack, phone, creds, odd, broken   what isn't a link
--   editor, route                      links the page's `open` takes
--   local   a link to localhost: with no gate (ds/links: the app's) it goes
--           the roads of any web link

ui.theme.strict("warn")
local ds = require("@ds")
ds.setup()
local Markdown = require("@ds/markdown")
local Links = require("@ds/links")

local calls = ui.state("md_calls", "")
local function note(line: string)
	calls:set(calls:peek() .. line .. "\n")
end
local who = ui.state("md_who", "lane1")

Links.opener = function(url: string, owner: string?): boolean
	note(`opener:{owner or "-"}:{url}`)
	return true
end
Links.panel = function(url: string, owner: string?): boolean
	note(`panel:{owner or "-"}:{url}`)
	return true
end
Links.in_app = function(): boolean
	return true
end

local function keys(mods: any?): string
	return if mods then `{if mods.cmd then "cmd" else ""}{if mods.alt then "alt" else ""}` else "-"
end

local function open(target: string, mods: any?)
	note(`open:{target}:{keys(mods)}`)
end

local function block(id: string, text: string, props: { [string]: any }?): Node
	local p = table.clone(props or {})
	p.key = id
	p.text = text
	return ui.column { id = id, w_full = true, Markdown(p :: any) }
end

return ui.column {
	id = "links",
	w_full = true,
	p = "$space.6",
	gap = "$space.2",
	block("plain", "[docs](https://example.com/a.rs)"),
	block("lane", "[docs](https://example.com/a.rs)", { owner = "lane9", open = open }),
	block("follow", "[docs](https://example.com/b.rs)", {
		owner = function(): string?
			return who:get()
		end,
		open = open,
	}),
	block("bare", "https://example.com/z", { owner = "lane9", open = open }),
	block("slack", "[slack](slack://x)", { owner = "lane9", open = open }),
	block("phone", "[phone](tel:123)"),
	block("creds", "[creds](https://user:pw@evil.example/)", { open = open }),
	block("odd", "[odd](https://a.com/%zz)"),
	block("broken", "[broken](javascript:alert(1))", { open = open }),
	block("editor", "[editor](vscode://file/work/a.rs:12)", { open = open }),
	block("route", "[prefs](zeron://settings/providers)", { open = open }),
	block("path", "[parser](Cargo.toml:12)", { open = open }),
	-- (A link CommonMark doesn't take, its address having a space: its words
	-- as written, the address in them no link.)
	block("spaced", "[broken](https://exa mple.com) and [ok](https://example.com)", { open = open }),
	block("spaced_run", "**[broken]**(https://exa mple.com) and [**ok**](https://example.com)", { open = open }),
	-- (An address written bare keeps being a link: a sentence's end, brackets.)
	block("sentence", "xem https://github.com.", { open = open }),
	block("bracketed", "(https://a.com)", { open = open }),
	-- (No gate in this VM, a plugin's: localhost is a link as any other.)
	block("local", "[dev](http://localhost:3000/a)", { owner = "lane9" }),
	ui.button {
		"Move",
		id = "move",
		on_click = function()
			who:set("lane2")
		end,
	},
}
