--!strict

type Seen = { number: number, state: string, review: string?, asked: boolean?, ci: string? }

local function news(was: Seen, now: Seen): string?
	if now.state ~= was.state then
		if now.state == "merged" then
			return "merged"
		elseif now.state == "closed" then
			return "closed"
		end
		return nil
	end
	if now.state ~= "open" then
		return nil
	end
	if now.asked == true and was.asked ~= true then
		return "review_wanted"
	end
	if now.review == "changesRequested" and was.review ~= "changesRequested" then
		return "changes"
	end
	if now.ci == "failed" and was.ci ~= "failed" then
		return "failing"
	end
	return nil
end

return function(zeron: any, watch: any)
	local seen = zeron.store("pr_seen", {} :: { [string]: Seen })

	local function saw(ids: { string })
		local before = seen:peek() or {}
		local after = table.clone(before)
		local changed = false
		for _, id in ids do
			local pr = watch.current(id)
			if pr then
				local now: Seen = { number = pr.number, state = pr.state or "open", review = pr.review, asked = pr.requested_of_you, ci = pr.ci }
				local was = before[id]
				local same = was
					and was.number == now.number
					and was.state == now.state
					and was.review == now.review
					and was.asked == now.asked
					and was.ci == now.ci
				if not same then
					after[id] = now
					changed = true
					local said = if was and was.number == now.number then news(was, now) else nil
					if said then
						local session = zeron.context_of("session", id) or {}
						zeron.notify({
							title = zeron.s("notices.title", { number = now.number, said = zeron.s(`notices.{said}`) }),
							body = session.title or pr.title or "",
							session = id,
						})
					end
				end
			end
		end
		if changed then
			seen:set(after)
		end
	end

	watch.on_change(function(id: string)
		saw({ id })
	end)
	ui.effect(function()
		local ok, all = pcall(zeron.github.heard)
		local ids: { string } = {}
		for id, pr in (if ok and type(all) == "table" then all else {}) do
			if type(pr) == "table" then
				table.insert(ids, id)
			end
		end
		saw(ids)
	end)
end
