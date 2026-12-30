local ds = require("@ds")
ds.setup()

local mode = ui.state("git_fixture.mode", "tab")
local view = ui.state("git_fixture.view", "changes")
local commit = ui.state("git_fixture.commit", nil :: any)
ui.command {
	id = "fixture.open_merge",
	title = "Open the merge commit's tab",
	run = function()
		commit:set({
			sha = "1111111111111111111111111111111111111111",
			subject = "Merge main into feature/graph",
			parents = { "2222222222222222222222222222222222222222", "5555555555555555555555555555555555555555" },
			author = "Ada Lovelace",
			email = "x@example.com",
			at = 1793637057,
			refs = { "HEAD -> feature/graph", "origin/feature/graph" },
		})
		view:set("commit")
	end,
}
local width = ui.state("git_fixture.width", 0)
local light = ui.state("git_fixture.light", false)
local scope = ui.state("git_fixture.scope", "")
local panel_key = ui.state("git_fixture.panel_key", { key = "", n = 0 })
local menu_ask = ui.state("git_fixture.menu_ask", nil :: any)
ui.command {
	id = "fixture.menu_run",
	title = "Run a commit menu item",
	run = function()
		ui.invoke("plugin.git.menu_run", menu_ask:peek())
	end,
}

local composed = ui.state("git_fixture.composed", {} :: any)
ui.effect(function()
	ui.shared("plugin.git.composed", {} :: any):set(composed:get())
end)
local function carried(hovered: boolean)
	composed:set({ [ui.json.encode({ p = "crates/graph/src/lanes.rs", k = { "n19", "n20", "n21" } })] = { hovered = hovered } })
end
ui.command {
	id = "fixture.comment_marks",
	title = "A comment carried on lanes.rs",
	run = function()
		carried(false)
	end,
}
ui.command {
	id = "fixture.comment_lit",
	title = "A comment carried on lanes.rs, its chip pointed at",
	run = function()
		carried(true)
	end,
}

return ui.presence(function(): string
	return `{mode:get()}|{view:get()}|{light:get()}|{scope:get()}|{(commit:get() or {}).sha or ""}`
end, function(): Node
	local scheme = if light:peek() then "light" else "dark"
	local inner: Node
	if mode:peek() == "empty" then
		inner = ui.column {
			id = "panel-empty",
			provide = { panel_key = panel_key },
			w_full = true,
			grow = 1,
			items = "center",
			justify = "center",
			p = "$space.4",
			ui.column {
				w_full = true,
				max_w = 320,
				gap = "$space.1",
				ui.text { "Open a tab", w_full = true, align = "center", mb = "$space.3", text_size = "$font.size.lg", weight = "$font.weight.medium", color = "$text.primary" },
				ui.column {
					hook = "panel.empty",
					w_full = true,
					gap = "$space.1",
					ui.row { id = "panel-open-browser", w_full = true, h = 36, px = "$space.2", items = "center", ui.text { "Browser", text_size = "$font.size.md" } },
				},
			},
		}
	else
		inner = ui.column {
			w_full = true,
			max_w = function(): number
				local now = width:get()
				return if now > 0 then now else 100000
			end,
			h_full = true,
			provide = { tab = (function(): any
				local v = view:peek()
				if v == "commit" then
					local c = commit:peek()
					return { kind = "git-commit", title = c and c.subject or "", data = { session = "s1", key = c and `commit:{c.sha}`, commit = c } }
				end
				return { kind = if v == "history" then "git-history" else "git-changes", title = if v == "history" then "History" else "Changes", data = { session = "s1", scope = if scope:peek() ~= "" then scope:peek() else nil } }
			end)() },
			ui.column { id = "slot", class = "plugin-tab plugin-git", w_full = true, h_full = true, ui.text { "placeholder" } },
		}
	end
	return ui.column {
		id = "root",
		w_full = true,
		h_full = true,
		items = "center",
		theme = `zeron-{scheme}`,
		bg = "$zeron.window",
		provide = { session = "s1", panel = "fixture-panel" },
		inner,
	}
end, { w_full = true, h_full = true })
