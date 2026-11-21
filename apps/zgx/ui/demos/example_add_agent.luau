-- Settings: adding an agent. Every agent that speaks the Agent Client
-- Protocol, a page of its own inside Providers rather than a panel over
-- it: the registry searched, one agent read before it is added (where it
-- is from, what adding it takes on the device, where its models and
-- sign-in come from), the add in the same place, done or failed; and a
-- form for an agent of your own. The pages are the app's own
-- (screens/settings/add_agent: `registry_page`, `agent_page`, `own_page`)
-- on a fake registry (styleguide/fixtures/settings); the switch picks the
-- page and what the registry says, and Add on an agent really adds it.

local kit = require("@demos/example_kit")

local shown = ui.state("ex_add_state", "browse")
local view = ui.state("ex_add_view", "add")

-- Which page each choice is, and the choice each page is.
local VIEW: { [string]: string } = {
	providers = "agents",
	browse = "add",
	looking = "add",
	unreachable = "add",
	details = "agent:gemini",
	added = "agent:gemini",
	refused = "agent:kimi",
	own = "own",
}
local function choice_of(v: string): string
	if v == "agents" then
		return "providers"
	elseif v == "add" then
		return "browse"
	elseif v == "agent:kimi" then
		return "refused"
	elseif v == "agent:gemini" then
		return "details"
	end
	return v
end

return {
	id = "ex_add_agent",
	title = "Add an agent",
	about = "Settings → Providers → Add an agent: the registry's agents searched, each read before it is added (its maker, version, license, source, what adding it takes on the device), the add in place, done or failed; and a form for an agent of your own.",
	demo = function()
		return kit.with_settings(function(fixture: any): Node
			local add_agent = fixture.screens.add_agent
			-- The way the pages move between them, as Providers' own is.
			local nav = {
				go = function(v: string)
					local id = string.match(v, "^agent:(.+)$")
					if id then
						add_agent.visit(id)
					end
					if v ~= view:peek() then
						shown:set(choice_of(v))
						view:set(v)
					end
				end,
				device = function(): string
					return ui.t("settings.providers.this_mac"):get()
				end,
			}
			ui.effect(function()
				local s = shown:get()
				if s == "providers" then
					fixture.providers("ready")
				else
					fixture.registry(if s == "unreachable" then "unavailable" else s)
				end
				view:set(VIEW[s] or "add")
			end)
			-- (Each page in its own fault's reach: one that breaks says so.)
			local function page(v: string): Node
				return kit.real(function(): Node
					if v == "agents" then
						return fixture.screens.providers.view()
					end
					local id = string.match(v, "^agent:(.+)$")
					return ui.column {
						w_full = true,
						items = "center",
						if v == "add"
							then add_agent.registry_page(nav)
							elseif v == "own" then add_agent.own_page(nav)
							else add_agent.agent_page(id or "", nav),
					}
				end)
			end
			return kit.stage {
				states = {
					{ value = "providers", label = "Providers" },
					{ value = "browse", label = "Registry" },
					{ value = "looking", label = "Looking" },
					{ value = "unreachable", label = "Unreachable" },
					{ value = "details", label = "An agent" },
					{ value = "added", label = "On this device" },
					{ value = "refused", label = "Add refused" },
					{ value = "own", label = "Your own" },
				},
				state = shown,
				w = 900,
				h = 640,
				kit.settings {
					page = "providers",
					ui.presence(function(): string
						return view:get()
					end, page, { w_full = true }),
				},
			}
		end)
	end,
}
