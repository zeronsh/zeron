local M = {}

export type Holo = "aurora" | "reverse" | "secret" | "starlight" | "glyph"
M.HOLOS = { "aurora", "reverse", "secret", "starlight", "glyph" } :: { Holo }

export type Card = { scene: number, holo: Holo, sky: number }

local TWO_16 = 0x10000
local TWO_32 = 0x100000000

local function mul32(a: number, b: number): number
	local a_lo = a % TWO_16
	local a_hi = (a - a_lo) / TWO_16
	local lo = (a_lo * b) % TWO_32
	local hi = ((a_hi * b) % TWO_16) * TWO_16
	return (lo + hi) % TWO_32
end

local function fmix32(h: number): number
	h = bit32.bxor(h, bit32.rshift(h, 16))
	h = mul32(h, 0x85ebca6b)
	h = bit32.bxor(h, bit32.rshift(h, 13))
	h = mul32(h, 0xc2b2ae35)
	h = bit32.bxor(h, bit32.rshift(h, 16))
	return h
end

M.mix = fmix32

function M.hash(s: string): number
	local h = 0x811c9dc5
	for i = 1, #s do
		h = bit32.bxor(h, string.byte(s, i))
		h = mul32(h, 0x01000193)
	end
	return fmix32(h)
end

function M.pick(seed: string, scenes: number): Card
	return {
		scene = M.hash(seed .. ":scene") % scenes,
		holo = M.HOLOS[M.hash(seed .. ":holo") % #M.HOLOS + 1],
		sky = M.hash(seed .. ":sky"),
	}
end

return M
