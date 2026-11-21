-- Settings: plugins. What's installed on a computer and what's yours: the
-- page is the app's own (screens/plugins/page `View`) on a fake engine
-- (styleguide/fixtures/settings): its search and tabs, each plugin's switch,
-- Review while one waits for you, Update, the folder when one can't load,
-- Install, and another of your computers' plugins from the device choice.
-- The switch sets what the engine says: the list, none, loading, offline,
-- or the account's setup unfinished.

local kit = require("@demos/example_kit")

local shown = ui.state("ex_pl_state", "ready")

return {
	id = "ex_plugins",
	title = "Plugins",
	about = "Settings → Plugins, the app's own screen on a fake engine: what's installed and what's yours, searched; each switched on or off, reviewed while it waits for you, updated or removed, and more installed from a link or a file; another computer's plugins. And what shows while the list loads, when the engine can't be reached, when the account's setup isn't finished, and when there are none.",
	demo = function()
		return kit.with_settings(function(fixture: any): Node
			ui.effect(function()
				fixture.plugins(shown:get())
			end)
			return kit.stage {
				states = {
					{ value = "ready", label = "Ready" },
					{ value = "empty", label = "Empty" },
					{ value = "loading", label = "Loading" },
					{ value = "offline", label = "Offline" },
					{ value = "setup", label = "Setup unfinished" },
				},
				state = shown,
				w = 900,
				h = 640,
				kit.settings {
					page = "plugins",
					kit.real(function(): Node
						return fixture.screens.plugins.View()
					end),
				},
			}
		end)
	end,
}
