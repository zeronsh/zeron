-- Settings → General → "Custom worktree location": the engine's own
-- setting (crates/engine/src/worktree_settings.rs). Turning it on waits
-- for a folder: the engine takes a custom directory only with one, so
-- the switch opens the folder field, and the folder's own commit turns
-- it on. A refusal says why, and the field stays open for another path.
-- On the shell in ui/shell_fixture.luau.

local PAGE = "#settings-page"
local LABEL = "Custom worktree location"
local FOLDER = `{PAGE} >> role:textbox ~"Worktree folder"`

local function shows(app: any, text: string): boolean
	return app:tree(PAGE):find(text, 1, true) ~= nil
end

local function asked(app: any, entry: string): boolean
	for _, c in (app:state("settings_stub_calls") :: any) or {} do
		if c == entry then
			return true
		end
	end
	return false
end

-- How many times `entry` was asked for.
local function asked_times(app: any, entry: string): number
	local n = 0
	for _, c in (app:state("settings_stub_calls") :: any) or {} do
		if c == entry then
			n += 1
		end
	end
	return n
end

local function open(): any
	local app = mount("shell_fixture.luau")
	app:resize(1200, 900)
	app:frames(30)
	app:command("settings_stub.sign_in")
	app:command("shell.settings")
	app:frames(20)
	-- (The switch is below the page's fold: scrolled to first.)
	app:scroll(PAGE, 400)
	app:frames(10)
	return app
end

test("turning it on waits for a folder, and the folder turns it on", function()
	local app = open()
	local switch = `{PAGE} >> role:switch "{LABEL}"`
	-- Off to begin with, and no folder under it.
	expect(app:tree(switch)).to_contain("unchecked")
	expect(app:has(FOLDER)).to_be(false)
	-- On: nothing is sent (the engine takes a folder only with one), and
	-- the folder field opens under it.
	app:click(switch)
	app:frames(10)
	expect(app:tree(switch)).never.to_contain("unchecked")
	expect(app:has(FOLDER)).to_be(true)
	expect(asked(app, "settings.engine:SetWorktreeSettings")).to_be(false)
	expect(shows(app, "Choose a folder to turn this on.")).to_be(true)
	-- The folder, committed: the engine is asked, and the switch follows.
	app:fill(FOLDER, "/Volumes/Data2/zeron-worktrees")
	app:key("Enter")
	app:frames(10)
	expect(asked(app, "settings.engine:SetWorktreeSettings:/Volumes/Data2/zeron-worktrees")).to_be(true)
	expect(app:tree(switch)).never.to_contain("unchecked")
	-- Off again: the engine is asked, and keeps the folder for next time.
	app:click(switch)
	app:frames(10)
	expect(asked_times(app, "settings.engine:SetWorktreeSettings:/Volumes/Data2/zeron-worktrees")).to_be(2)
	expect(app:tree(switch)).to_contain("unchecked")
	expect(app:has(FOLDER)).to_be(false)
end)

test("a folder the engine refuses says why, and the field stays open", function()
	local app = open()
	local switch = `{PAGE} >> role:switch "{LABEL}"`
	app:click(switch)
	app:frames(10)
	-- The engine refuses the folder, and says why (its own words, said as
	-- what to do).
	app:set_state("settings_stub_refuse_word", "not_absolute")
	app:command("settings_stub.refuse_next")
	app:fill(FOLDER, "not/absolute")
	app:key("Enter")
	app:frames(10)
	expect(shows(app, "Choose an absolute folder path.")).to_be(true)
	-- The folder is still there, for another path.
	expect(app:has(FOLDER)).to_be(true)
	expect(app:tree(switch)).never.to_contain("unchecked")
end)
