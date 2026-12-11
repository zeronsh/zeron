--!strict

local function calls(app: any): { string }
	return (app:state("multiplayer_stub_calls") :: any) or {}
end

local function has_call(app: any, prefix: string): boolean
	for _, c in calls(app) do
		if string.sub(c, 1, #prefix) == prefix then
			return true
		end
	end
	return false
end

local function mount_signed_in(seed: boolean?): any
	local app = mount("shell_fixture.luau")
	app:resize(1200, 900)
	app:frames(30)
	expect(app:has("#shell-sidebar >> #shared-section")).to_be(false)
	app:command("settings_stub.sign_in")
	app:frames(20)
	if seed then
		app:command("multiplayer_stub.seed_default")
		app:frames(20)
	end
	return app
end

test("multiplayer-m2: shared sidebar shows badges and filters and opens shared sessions with presence", function()
	local app = mount_signed_in(true)

	expect(app:has("#shell-sidebar >> #shared-section")).to_be(true)
	expect(app:has('#shell-sidebar >> #shared-row-sh_org_cloud_driver >> "Org auth refactor"')).to_be(true)
	expect(app:has('#shell-sidebar >> #shared-row-sh_org_cloud_driver >> "Org Cloud"')).to_be(true)
	expect(app:has('#shell-sidebar >> #shared-row-sh_org_cloud_driver >> "Driver"')).to_be(true)

	expect(app:has('#shell-sidebar >> #shared-row-sh_direct_viewer >> "Billing webhook audit"')).to_be(true)
	expect(app:has('#shell-sidebar >> #shared-row-sh_direct_viewer >> "Personal Cloud"')).to_be(true)
	expect(app:has('#shell-sidebar >> #shared-row-sh_direct_viewer >> "Viewer"')).to_be(true)

	expect(app:has('#shell-sidebar >> #shared-row-sh_frozen_local >> "Frozen prod trace"')).to_be(true)
	expect(app:has('#shell-sidebar >> #shared-row-sh_frozen_local >> "grace-mbp"')).to_be(true)
	expect(app:has('#shell-sidebar >> #shared-row-sh_frozen_local >> "Frozen"')).to_be(true)

	-- Filter: Shared with me -> direct shares only
	app:click("#shared-filter-direct")
	app:frames(10)
	expect(app:has("#shared-row-sh_direct_viewer")).to_be(true)
	expect(app:has("#shared-row-sh_org_cloud_driver")).to_be(false)

	-- Filter: Org-wide -> org-shared sessions only
	app:click("#shared-filter-org")
	app:frames(10)
	expect(app:has("#shared-row-sh_org_cloud_driver")).to_be(true)
	expect(app:has("#shared-row-sh_frozen_local")).to_be(true)
	expect(app:has("#shared-row-sh_direct_viewer")).to_be(false)

	-- Filter: All -> shows all three
	app:click("#shared-filter-all")
	app:frames(10)
	expect(app:has("#shared-row-sh_org_cloud_driver")).to_be(true)
	expect(app:has("#shared-row-sh_direct_viewer")).to_be(true)
	expect(app:has("#shared-row-sh_frozen_local")).to_be(true)

	-- Click opens the shared session and shows live presence + Team Notes badge
	app:click("#shared-row-sh_org_cloud_driver")
	app:frames(20)
	expect(app:state("shell_route_path")).to_be("/session/sh_org_cloud_driver")
	expect(app:has("#session-readonly-banner")).to_be(false)
	expect(app:has("#titlebar >> #presence-stack")).to_be(true)
	expect(app:has('#titlebar >> #presence-stack >> "Grace Hopper typing..."')).to_be(true)
	expect(app:has('#titlebar >> #share-team-notes-btn >> "1"')).to_be(true)

	-- Collapsing Shared hides the rows cleanly
	app:click("#shared-section-toggle")
	app:frames(10)
	expect(app:has("#shared-row-sh_org_cloud_driver")).to_be(false)
end)

test("multiplayer-m2: Share popover configures org access, members, local safety, stop sharing, and policy gating", function()
	local app = mount_signed_in(false)
	app:click('#shell-sidebar >> "Fix the build"')
	app:frames(20)
	expect(app:has("#session-readonly-banner")).to_be(false)
	expect(app:has("#titlebar >> #share-popover-trigger")).to_be(true)

	-- Open Share popover on Ada's local session (a1)
	app:click("#titlebar >> #share-popover-trigger")
	app:frames(15)
	expect(app:has("#share-popover")).to_be(true)
	expect(app:has("#share-switch-local-write")).to_be(true)
	expect(app:has("#share-switch-local-terminal")).to_be(true)
	expect(app:has("#share-switch-owner-approvals")).to_be(true)

	-- Toggle local write opt-in
	app:click('#share-switch-local-write >> role:switch')
	app:frames(15)
	expect(has_call(app, "multiplayer.update_share:a1:none:lw=true")).to_be(true)

	-- Grant org viewers access
	app:click("#share-org-viewer")
	app:frames(15)
	expect(has_call(app, "multiplayer.update_share:a1:viewer")).to_be(true)

	-- Add Grace as Driver, then remove Grace
	app:click("#share-add-driver-user_grace")
	app:frames(15)
	expect(has_call(app, "multiplayer.add_member:a1:user_grace:driver")).to_be(true)
	expect(app:has("#share-member-user_grace")).to_be(true)

	app:click("#share-remove-user_grace")
	app:frames(15)
	expect(has_call(app, "multiplayer.remove_member:a1:user_grace")).to_be(true)
	expect(app:has("#share-member-user_grace")).to_be(false)

	-- Policy: disallow local-host drivers -> disables Org Drivers & member Driver button while leaving Org Viewers enabled
	app:command("multiplayer_stub.policy_allow_org_no_local_drivers")
	app:frames(15)
	expect(app:tree("#share-org-driver")).to_contain("disabled")
	expect(app:tree("#share-add-driver-user_grace")).to_contain("disabled")
	expect(app:tree("#share-org-viewer")).never.to_contain("disabled")

	-- Policy: disallow whole-org sharing -> disables Org Viewers and Org Drivers
	app:command("multiplayer_stub.policy_restrict_all")
	app:frames(15)
	expect(app:tree("#share-org-viewer")).to_contain("disabled")
	expect(app:tree("#share-org-driver")).to_contain("disabled")
	expect(app:has('#share-popover >> "Disabled by organization policy"')).to_be(true)

	-- Stop sharing removes share and closes popover
	app:click("#share-stop-btn")
	app:frames(15)
	expect(has_call(app, "multiplayer.unshare:a1")).to_be(true)

	-- Adding a teammate directly to an unshared chat creates the share via UpdateChatShare
	app:click("#titlebar >> #share-popover-trigger")
	app:frames(15)
	app:click("#share-add-viewer-user_grace")
	app:frames(15)
	expect(has_call(app, "multiplayer.update_share:a1:none")).to_be(true)
	expect(app:has("#share-member-user_grace")).to_be(true)
end)

test("multiplayer-m2: Team Notes displays non-agent notice, posts with @mention, edits, and deletes", function()
	local app = mount_signed_in(true)
	app:click("#shared-row-sh_org_cloud_driver")
	app:frames(20)

	-- Open Team Notes tab via titlebar button
	app:click("#titlebar >> #share-team-notes-btn")
	app:frames(20)
	expect(app:has("#team-notes-panel")).to_be(true)
	expect(app:has('#team-notes-agent-notice >> "Not visible to the coding agent"')).to_be(true)
	expect(app:has('#team-note-note_grace_1 >> "Please check token expiry handling"')).to_be(true)
	expect(app:has("#team-note-edit-note_grace_1")).to_be(false)

	-- Open @mention picker and insert @grace
	app:click("#team-notes-mention-btn")
	app:frames(10)
	expect(app:has("#team-notes-mention-picker")).to_be(true)
	app:click("#team-note-mention-user_grace")
	app:frames(10)

	app:fill('#team-notes-input-wrap >> role:textbox', "@grace check auth guard")
	app:frames(10)
	app:click("#team-notes-post-btn")
	app:frames(20)

	expect(has_call(app, "multiplayer.post_comment:sh_org_cloud_driver:user_grace:@grace check auth guard")).to_be(true)
	expect(app:has('#team-notes-stream >> "@grace check auth guard"')).to_be(true)

	-- Edit caller's posted note (note_101)
	app:hover("#team-note-note_101")
	app:frames(5)
	app:click("#team-note-edit-note_101")
	app:frames(15)
	app:fill('#team-note-edit-input-note_101 >> role:textbox', "Edited team note")
	app:frames(10)
	app:click("#team-note-save-note_101")
	app:frames(20)
	expect(has_call(app, "multiplayer.edit_comment:sh_org_cloud_driver:note_101:Edited team note")).to_be(true)
	expect(app:has('#team-notes-stream >> "Edited team note"')).to_be(true)
	expect(app:has('#team-note-note_101 >> "· edited"')).to_be(true)

	-- Delete caller's note
	app:hover("#team-note-note_101")
	app:frames(5)
	app:click("#team-note-delete-note_101")
	app:frames(20)
	expect(has_call(app, "multiplayer.delete_comment:sh_org_cloud_driver:note_101")).to_be(true)
	expect(app:has('#team-notes-stream >> "Edited team note"')).to_be(false)
end)

test("multiplayer-m2: Viewer and Frozen sessions display read-only banner and guard composer", function()
	local app = mount_signed_in(true)

	-- Viewer session
	app:click("#shared-row-sh_direct_viewer")
	app:frames(20)
	expect(app:has("#session-readonly-banner")).to_be(true)
	expect(app:has('#session-readonly-banner >> "Viewing read-only — post a Team Note or wait for Driver access"')).to_be(true)
	app:fill('#chat-composer >> role:textbox', "Attempted turn")
	app:frames(10)
	expect(app:tree('#chat-composer >> role:button "Send message"')).to_contain("disabled")
	local before_sent = #(app:state("fixture_sent") or {})
	app:key("Return")
	app:frames(10)
	expect(#(app:state("fixture_sent") or {})).to_be(before_sent)

	-- Banner Team Notes button opens notes panel
	app:click('#session-readonly-banner >> role:button "Team Notes"')
	app:frames(20)
	expect(app:has("#team-notes-panel")).to_be(true)

	-- Frozen local session (even when caller has Driver role)
	app:click("#shared-row-sh_frozen_local")
	app:frames(20)
	expect(app:has("#session-readonly-banner")).to_be(true)
	expect(app:has('#session-readonly-banner >> "This session is frozen — reading history and Team Notes only"')).to_be(true)
	expect(app:tree('#chat-composer >> role:button "Send message"')).to_contain("disabled")
end)
