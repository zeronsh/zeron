local M = {}

export type Plan = { id: string, name: string, price_cents: number, monthly_credits: number }
export type Current = Plan & { status: string, period_end: number?, cancel_at_period_end: boolean }
export type Credits = { monthly: number, monthly_total: number, monthly_ends: number?, extra: number, total: number }
export type Status = {
	available: boolean,
	plan: Current?,
	credits: Credits,
	plans: { Plan },
	pack: { price_cents: number, credits: number },
	has_customer: boolean,
}

M.MAX_PACKS = 20

function M.status(): any
	return ui.call("billing.status", nil)
end

function M.subscribe(plan: string): any
	return ui.call("billing.checkout", { kind = "subscription", plan = plan })
end

function M.buy(packs: number): any
	return ui.call("billing.checkout", { kind = "credits", packs = packs })
end

function M.manage(): any
	return ui.call("billing.portal", nil)
end

return M
