local policy = {}

function policy.length(enabled: boolean?, max_chars: number?): number?
	if enabled ~= true then
		return nil
	end
	return math.clamp(math.floor(max_chars or 240), 40, 240)
end

function policy.auto(value: any): boolean
	if type(value) ~= "string" then
		return value == nil
	end
	local trimmed = string.match(value, "^%s*(.-)%s*$")
	return trimmed == "" or string.lower(trimmed or "") == "auto"
end

function policy.follow_up(reply: string): string?
	local text = string.lower(string.sub(reply, -4096))
	local tests_failed = string.find(text, "%f[%a]tests?%s+failed%f[%A]")
		or string.find(text, "%f[%a]tests?%s+still%s+fail%f[%A]")
		or string.find(text, "%f[%a]tests%s+are%s+failing%f[%A]")
	local tests_passed = string.find(text, "%f[%a]tests?%s+passed%f[%A]")
	if tests_failed and (not tests_passed or tests_failed > tests_passed) then
		return "Fix the failing tests and rerun them."
	end
	local build_failed = string.find(text, "%f[%a]build%s+failed%f[%A]")
		or string.find(text, "%f[%a]build%s+is%s+failing%f[%A]")
	local build_passed = string.find(text, "%f[%a]build%s+passed%f[%A]")
	if build_failed and (not build_passed or build_failed > build_passed) then
		return "Fix the build and verify the result."
	end
	if not tests_passed and (string.find(text, "%f[%a]tests%s+were%s+not%s+run%f[%A]")
		or string.find(text, "%f[%a]did%s+not%s+run%s+the%s+tests%f[%A]")
		or string.find(text, "%f[%a]did%s+not%s+run%s+tests%f[%A]"))
	then
		return "Run the tests and report the results."
	end
	if string.find(text, "not yet verified", 1, true) or string.find(text, "verification is pending", 1, true) then
		return "Verify the changes and report back."
	end
	return nil
end

return policy
