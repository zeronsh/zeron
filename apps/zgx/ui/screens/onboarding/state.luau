local api = require("@account/api")

export type Step = "signin" | "appearance" | "username" | "card" | "org" | "invite" | "github" | "providers" | "done"
export type Path = "signed_in" | "skipped"
export type Appearance = "system" | "dark" | "light"
export type Account = "create" | "existing"
export type SignIn = "ready" | "waiting" | "failed"

local M = {}

M.PATHS = {
	signed_in = { "signin", "appearance", "username", "card", "org", "invite", "github", "providers", "done" },
	skipped = { "signin", "appearance", "providers", "done" },
} :: { [Path]: { Step } }

M.WELCOME = { "signin", "username", "card", "done" } :: { Step }
M.welcome = ui.shared("onboarding.welcome", false):peek() == true

export type Scope = "account" | "device"
M.PAGES = {
	appearance = "device",
	username = "account",
	card = "account",
	org = "account",
	invite = "account",
	github = "account",
	providers = "device",
} :: { [string]: Scope }
M.NEWS = {} :: { string }

M.device_done = ui.persist("onboarding_done", {} :: { [string]: boolean })
M.passed = ui.state("passed", {} :: { [string]: boolean })
M.replay = ui.shared("onboarding.replay", false):peek() == true

local start = ui.shared("onboarding.start", "signin"):peek() :: Step
M.step = ui.state("step", start)
M.path = ui.state("path", "skipped" :: Path)
M.name_done = ui.state("name_done", false)
M.claimed = ui.state("claimed", false)
M.card = ui.state("card", nil :: api.Card?)
M.card_dealt = ui.state("card_dealt", false)
M.wall_again = ui.state("wall_again", false)

local visits = require("@app/screens/visits").new("onboarding", function(): string?
	return M.step:get()
end)
M.visit = visits.visit
M.once_a_visit = visits.once
M.ask_until_answered = visits.ask_until_answered
M.answered = visits.answered
M.answer = visits.answer
M.org_done = ui.state("org_done", false)
M.org_admin = ui.state("org_admin", false)
M.org_name = ui.state("org_name", "")
M.invited = ui.state("invited", {} :: { string })
M.account = ui.state("account", "create" :: Account)
M.signin = ui.state("signin", "ready" :: SignIn)
M.appearance = ui.persist("appearance", "system" :: Appearance)
M.last_org = ui.persist("last_org", "")

local function way(): { Step }
	local path = M.path:get()
	return if M.welcome and path == "signed_in" then M.WELCOME else M.PATHS[path]
end

function M.order(): { Step }
	local order = way()
	local name_done, org_done = M.name_done:get(), M.org_done:get()
	local out: { Step } = {}
	for _, s in order do
		local passed = (name_done and s == "username")
			or (org_done and (s == "org" or (s == "invite" and not M.org_admin:get())))
		if not passed then
			table.insert(out, s)
		end
	end
	return out
end

-- The address a name makes (zeron.sh/<slug>): lower case, every run of
-- anything but letters and digits one hyphen, none at either end. Name
-- your organization's line, and its page's proposal.
function M.slug(s: string): string
	local out = string.gsub(string.lower(s), "[^%w]+", "-")
	return (string.gsub(out, "^%-*(.-)%-*$", "%1"))
end

-- Where a step stands among the numbered ones (all but sign-in; done is
-- the last), and how many there are: the dots. Every step of the way through counts,
-- the ones passed over in this run too (a username already had, an
-- organization already in, pages finished before), so the dots stay put
-- as the run learns about the account. Nil for an unnumbered step.
function M.position(step: Step): (number?, number)
	local n: number? = nil
	local count = 0
	for _, s in way() do
		if s ~= "signin" then
			count += 1
			if s == step then
				n = count
			end
		end
	end
	return n, count
end

return M
