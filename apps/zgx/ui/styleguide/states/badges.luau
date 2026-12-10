-- Badges' states: each tone in each look and size, tags at rest, selected
-- and invalid, counts and dots, then the git badges in each of their states.
local ds = require("@ds")
local badge = require("@ds/badge")
local specimen = require("@styleguide/doc/specimen")

local TONES = { "neutral", "accent", "info", "success", "warning", "danger" }

local function name(tone: string): string
	return string.upper(string.sub(tone, 1, 1)) .. string.sub(tone, 2)
end

local function lit(): boolean
	return true
end

return function(): { Child }
	local tones: { any } = {}
	for _, tone in TONES do
		local t = tone :: any
		table.insert(tones, {
			label = tone,
			h = 40,
			cells = {
				ds.Badge { name(tone), tone = t },
				ds.Badge { name(tone), tone = t, size = "md" },
				ds.Badge { name(tone), tone = t, look = "solid" },
				ds.Badge { name(tone), tone = t, look = "outline" },
				ds.Badge { name(tone), tone = t, size = "md", dot = true },
				ds.Badge { name(tone), tone = t, size = "md", icon = "star-bold" },
				ds.Badge { "3", tone = t, look = "solid", shape = "pill" },
			},
		})
	end

	local tags: { any } = {}
	local TAGS: { { label: string, props: { [string]: any } } } = {
		{ label = "plain", props = {} },
		{ label = "with a hue", props = { hue = "violet" } },
		{ label = "with an icon", props = { icon = "git-branch" } },
		{ label = "removable", props = { on_remove = function() end } },
	}
	for _, kind in TAGS do
		local function tag(extra: { [string]: any }): Node
			local p: { [any]: any } = table.clone(kind.props)
			p[1] = "frontend"
			for k, v in extra do
				p[k] = v
			end
			return ds.Tag(p :: any)
		end
		table.insert(tags, {
			label = kind.label,
			h = 40,
			cells = {
				tag {},
				tag { selected = true },
				tag { invalid = true },
				tag { size = "sm" },
				tag { size = "sm", selected = true },
			},
		})
	end

	local counts: { any } = {}
	for _, tone in { "neutral", "accent", "danger" } do
		local t = tone :: any
		table.insert(counts, {
			label = tone,
			h = 40,
			cells = {
				ds.Count { n = 3, tone = t },
				ds.Count { n = 3, tone = t, solid = true },
				ds.Count { n = 240, tone = t, solid = true },
				ds.Dot { tone = t, label = name(tone) },
				ds.Dot { tone = t, pulse = true, label = name(tone) },
			},
		})
	end

	local prs: { any } = {}
	for _, state in { "open", "merged", "closed", "draft" } do
		local s = state :: any
		table.insert(prs, {
			label = state,
			h = 40,
			cells = {
				ds.PullRequestBadge { state = s, number = 1142 },
				ds.PullRequestBadge { state = s },
				ds.PullRequestBadge { state = s, size = "md" },
				ds.PullRequestBadge { state = s, number = 1142, lit = lit },
			},
		})
	end
	local reviews: { any } = {}
	for _, state in { "approved", "changes", "commented", "pending" } do
		local s = state :: any
		table.insert(reviews, {
			label = state,
			h = 40,
			cells = { ds.ReviewBadge { state = s }, ds.ReviewBadge { state = s, size = "sm" } },
		})
	end
	local checks: { any } = {}
	for _, state in { "passing", "failing", "running" } do
		local s = state :: any
		local passed = if state == "passing" then 12 elseif state == "failing" then 9 else 4
		table.insert(checks, {
			label = state,
			h = 40,
			cells = {
				ds.ChecksBadge { state = s, passed = passed, total = 12 },
				ds.ChecksBadge { state = s },
				ds.ChecksBadge { state = s, passed = passed, total = 12, size = "sm" },
			},
		})
	end

	local files: { any } = {}
	for _, status in { "added", "modified", "deleted", "renamed", "untracked", "conflict" } do
		local s = status :: any
		table.insert(files, {
			label = status,
			h = 32,
			cells = { ds.FileStatus { status = s }, ds.FileStatus { status = s, look = "badge" } },
		})
	end
	local diffs: { any } = {}
	for _, d in
		{
			{ label = "small", added = 12, removed = 3 },
			{ label = "large", added = 1240, removed = 191 },
			{ label = "only removed", added = 0, removed = 87 },
		}
	do
		table.insert(diffs, {
			label = d.label,
			h = 32,
			cells = {
				badge.DiffStat { added = d.added, removed = d.removed },
				badge.DiffStat { added = d.added, removed = d.removed, bar = true },
				badge.DiffStat { added = d.added, removed = d.removed, bar = true, size = "md" },
			},
		})
	end

	return {
		specimen.Set {
			specimen.Matrix {
				columns = { "soft", "soft, md", "solid", "outline", "a dot", "an icon", "solid pill" },
				rows = tones,
			},
		},
		specimen.Set {
			specimen.Matrix { columns = { "rest", "selected", "invalid", "sm", "sm, selected" }, rows = tags },
		},
		specimen.Set {
			specimen.Matrix { columns = { "count", "solid", "past its max", "dot", "dot, pulsing" }, rows = counts },
		},
		specimen.Set {
			specimen.Matrix { columns = { "number", "name", "md", "lit" }, rows = prs },
			specimen.Matrix { columns = { "md (its default)", "sm" }, rows = reviews },
			specimen.Matrix { columns = { "count", "name", "sm" }, rows = checks },
		},
		specimen.Set {
			specimen.Matrix { columns = { "letter", "badge" }, rows = files },
			specimen.Matrix { columns = { "plain", "bar", "bar, md" }, rows = diffs },
		},
	}
end
