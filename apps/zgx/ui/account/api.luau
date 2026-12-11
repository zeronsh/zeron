local auth = require("@account/auth")

local M = {}

export type Check = { available: boolean, reason: string? }
export type Badge = { id: string, name: string, icon: string? }
export type Card = {
	username: string,
	first_name: string,
	number: number,
	joined_on: string,
	badges: { Badge },
	scene: number,
	holo: string,
	sky: number,
}

function M.username(): any
	return ui.call("account.username")
end

function M.check(name: string): any
	return ui.call("account.check_username", name)
end

function M.claim(name: string): any
	return ui.call("account.claim_username", name)
end

function M.card(name: string): any
	return ui.call("account.card", name)
end

export type Org = { id: string, organization_id: string, name: string, role: string? }
export type PendingInvitation = {
	id: string,
	organization_id: string,
	organization_name: string?,
	email: string,
	role: string?,
	state: string?,
	expires_at: string?,
	created_at: string?,
}
export type OrgPolicies = {
	allowWholeOrgShare: boolean,
	allowLocalHostDrivers: boolean,
	allowLocalVaultLeases: boolean,
	defaultLocalApprovalOwnerOnly: boolean,
	orgCloudEnabled: boolean,
	orgCloudMemberMonthlyCreditCap: number?,
}

function M.orgs(): any
	return ui.call("account.orgs")
end

function M.create_org(name: string): any
	return ui.call("account.create_org", name)
end

function M.choose_org(organization_id: string): any
	return ui.call("account.choose_org", organization_id)
end

function M.switch_org(organization_id: string): any
	return ui.call("account.switch_org", { organization_id = organization_id })
end

function M.leave_org(organization_id: string): any
	return ui.call("account.leave_org", { organization_id = organization_id })
end

function M.delete_org(organization_id: string, confirm: string): any
	return ui.call("account.delete_org", { organization_id = organization_id, confirm = confirm })
end

function M.delete_org_signed_in(organization_id: string, confirm: string): any
	return ui.call("account.delete_org_signed_in", { organization_id = organization_id, confirm = confirm })
end

function M.pending_invitations(): any
	return ui.call("account.pending_invitations")
end

function M.accept_invitation(id: string): any
	return ui.call("account.accept_invitation", { id = id })
end

function M.decline_invitation(id: string): any
	return ui.call("account.decline_invitation", { id = id })
end

function M.org_policies(organization_id: string): any
	return ui.call("account.org_policies", { organization_id = organization_id })
end

function M.update_org_policies(organization_id: string, policies: { [string]: any }): any
	return ui.call("account.update_org_policies", { organization_id = organization_id, policies = policies })
end

function M.onboarding(): any
	return ui.call("account.onboarding")
end

function M.onboarded(ids: { string }): any
	return ui.call("account.onboarded", ids)
end

export type Invited = { sent: { string }, failed: { { email: string, error: string } } }

function M.invite(organization_id: string, emails: { string }): any
	return ui.call("account.invite", { organization_id = organization_id, emails = emails })
end

M.MIN, M.MAX = 3, 20

function M.normalise(raw: string): string
	local s = string.lower(raw)
	s = string.gsub(s, "^%s+", "")
	s = string.gsub(s, "%s+$", "")
	s = string.gsub(s, "^@", "")
	return s
end

function M.problem(u: string): string?
	if u == "" then
		return "empty"
	elseif string.find(u, "[^%w_%-]") then
		return "invalid"
	elseif not string.find(u, "^%w") then
		return "start"
	elseif #u < M.MIN then
		return "short"
	elseif #u > M.MAX then
		return "long"
	end
	return nil
end

function M.address(name: string): string
	return `zeron.sh/c/{name}`
end

function M.link(name: string): string
	local host = if auth.env:peek() == "staging" then "staging.zeron.sh" else "zeron.sh"
	return `https://{host}/c/{name}`
end

function M.since(joined_on: string): string
	local y, m, d = string.match(joined_on, "^(%d+)-(%d+)-(%d+)$")
	local month = tonumber(m or "")
	if not y or not month or month < 1 or month > 12 then
		return joined_on
	end
	return ui.t("time.date", { m = tostring(month), day = tostring(tonumber(d)), year = y }):get()
end

local BADGE_STYLES: { [string]: string } = { maintainer = "ink" }

function M.member(card: Card): { [string]: any }
	local badges = {}
	for _, b in card.badges do
		table.insert(badges, { label = b.name, style = BADGE_STYLES[b.id] or "outline" })
	end
	return {
		number = card.number,
		name = card.first_name,
		since = M.since(card.joined_on),
		scene = card.scene,
		holo = card.holo,
		sky = card.sky,
		badges = if #badges > 0 then badges else nil,
	}
end

local SAYS: { [string]: string } = {
	offline = "account.api.says.offline",
	signed_out = "account.api.says.signed_out",
	taken = "account.api.says.taken",
	reserved = "account.api.says.reserved",
	invalid = "account.api.says.invalid",
	already_claimed = "account.api.says.already_claimed",
	not_ready = "account.api.says.not_ready",
	rate_limited = "account.api.says.rate_limited",
	refused = "account.api.says.refused",
	org_limit = "account.api.says.org_limit",
	sole_member = "account.api.says.sole_member",
	expired = "account.api.says.expired",
	failed = "account.api.says.failed",
}

function M.says(word: string?): string
	return ui.t(SAYS[word or "failed"] or SAYS.failed):get()
end

return M
