-- A project's default tile, the same on every device: a copy of a repository (its `repository` identity shared by every clone, the key its name and icon are share

local M = {}

local DEFAULT_HUES = { "violet", "blue", "emerald", "sky", "amber", "rose", "lime", "teal", "orange", "indigo", "pink", "cyan" }
local HUE_CACHE_CAP = 512
local hue_cache: { [string]: string } = {}
local hue_ring: { string } = {}
local hue_head = 1

export type Copy = { id: string, repository: string?, created: number? }

function M.shared(repository: string?): string?
	if repository == nil or repository == "" or string.sub(repository, 1, 6) == "local:" then
		return nil
	end
	return repository
end

function M.key(p: Copy): string
	local identity = M.shared(p.repository)
	return if identity then `repo:{identity}` else p.id
end

function M.hue_of(key: string): string
	local cached = hue_cache[key]
	if cached then
		return cached
	end
	local n = 0
	for i = 1, #key do
		n = (n * 31 + string.byte(key, i)) % 9973
	end
	local hue = DEFAULT_HUES[n % #DEFAULT_HUES + 1]
	local evicted = hue_ring[hue_head]
	if evicted ~= nil then
		hue_cache[evicted] = nil
	end
	hue_ring[hue_head] = key
	hue_head = if hue_head >= HUE_CACHE_CAP then 1 else hue_head + 1
	hue_cache[key] = hue
	return hue
end

function M.hue(p: Copy): string
	return M.hue_of(M.shared(p.repository) or p.id)
end

local function compare_copies(a: Copy, b: Copy): boolean
	local x, y = a.created or math.huge, b.created or math.huge
	if x ~= y then
		return x < y
	end
	return a.id < b.id
end

function M.copies<T>(p: T & Copy, all: { T & Copy }): { T & Copy }
	local identity = M.shared(p.repository)
	if not identity then
		return { p }
	end
	local out = {}
	for _, q in all do
		if q.repository == identity then
			table.insert(out, q)
		end
	end
	if #out == 0 then
		return { p }
	end
	if #out > 1 then
		table.sort(out, compare_copies)
	end
	return out
end

function M.group_copies<T>(all: { T & Copy }): { [string]: { T & Copy } }
	local by_repo: { [string]: { T & Copy } } = {}
	local out: { [string]: { T & Copy } } = {}
	for _, p in all do
		local identity = M.shared(p.repository)
		if identity then
			local bucket = by_repo[identity]
			if not bucket then
				bucket = {}
				by_repo[identity] = bucket
			end
			table.insert(bucket, p)
		else
			out[p.id] = { p }
		end
	end
	for _, bucket in by_repo do
		if #bucket > 1 then
			table.sort(bucket, compare_copies)
		end
		for _, p in bucket do
			out[p.id] = bucket
		end
	end
	return out
end

return M
