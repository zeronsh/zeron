-- Settings: members. Who's in the organization, who's been asked, and what
-- each can do, with the ways out asked twice. The page is the app's own
-- (screens/settings/members `view`) on a fake edge
-- (styleguide/fixtures/settings): the switch sets who you are in the
-- organization (an admin, or a member who only sees who's there) and what
-- the edge answers (the organization or its members loading or failing, no
-- organization); the search, the roles, Remove, Invite and the invitations
-- are the real screen's, and change the fake organization as the edge would.

local kit = require("@demos/example_kit")

local shown = ui.state("ex_mem_state", "admin")

return {
	id = "ex_members",
	title = "Members",
	about = "Settings → Members, the app's own screen on a fake organization: everyone in it, found by name, each with a role to change and a way out for an admin; the invitations still open, resent or revoked; the organization's name. As a member, who is there and no more. And what shows while they load, when they fail, and when a search finds no one.",
	demo = function()
		return kit.with_settings(function(fixture: any): Node
			ui.effect(function()
				fixture.members(shown:get())
			end)
			return kit.stage {
				states = {
					{ value = "admin", label = "Admin" },
					{ value = "member", label = "Member" },
					{ value = "loading", label = "Loading" },
					{ value = "failed", label = "Failed" },
					{ value = "list_failed", label = "List failed" },
					{ value = "none", label = "No organization" },
				},
				state = shown,
				w = 900,
				h = 640,
				kit.settings {
					page = "members",
					kit.real(function(): Node
						return fixture.screens.members.view()
					end),
				},
			}
		end)
	end,
}
