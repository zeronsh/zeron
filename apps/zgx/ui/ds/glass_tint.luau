local M = {}

M.FULL = 40
M.LEAST = 0.25

function M.clarity(blur: number?): number
	if type(blur) ~= "number" or blur >= M.FULL then
		return 1
	end
	return M.LEAST + (1 - M.LEAST) * math.max(blur, 0) / M.FULL
end

function M.thicker(tint: string, keep: number): string?
	local rgb, a = string.match(tint, "^#(%x%x%x%x%x%x)(%x%x)$")
	if not rgb then
		return nil
	end
	local opacity = (tonumber(a, 16) :: number) / 255
	local thick = 1 - (1 - opacity) * math.clamp(keep, 0, 1)
	return string.format("#%s%02x", rgb, math.floor(thick * 255 + 0.5))
end

return M
