ui.theme.strict("warn")
local ds = require("@ds")
ds.setup()
local Activity = require("@ds/activity")
local ToolDetail = require("@ds/tool_detail")
local Mark = require("@ds/mark")
local ProviderCard = require("@ds/provider_card")
local Dropdown = require("@ds/dropdown")
local ModelPicker = require("@ds/model_picker")
local Settings = require("@ds/settings")
local ComposerAsk = require("@ds/composer_ask")
local GitChanges = require("@ds/git_changes")
local TabStrip = require("@ds/tab_strip")
local session_tabs = require("@app/screens/shell/session_tabs")
local sessions = require("@account/sessions")
local route = require("@app/screens/shell/route")

local mark_name = ui.state("ui_errors_mark_name", "claude" :: string?)
local dropdown_value = ui.state("ui_errors_dropdown_value", "dup" :: string?)
local dropdown_open = ui.state("ui_errors_dropdown_open", 0)
local dropdown_empty_mode = ui.state("ui_errors_dropdown_empty", false)
local model_value = ui.state("ui_errors_model_value", "claude/sonnet" :: string?)
local effort_value = ui.state("ui_errors_effort_value", "medium" :: string?)
local model_open = ui.state("ui_errors_model_open", 0)
local ask_chosen = ui.state("ui_errors_ask_chosen", {} :: { [string]: boolean })
local git_wrap = ui.state("ui_errors_git_wrap", true)
local git_split = ui.state("ui_errors_git_split", false)
local git_files_mode = ui.state("ui_errors_git_files_mode", "both")
local activity_mount = ui.state("ui_errors_activity_mount", "v1" :: string?)
local each_list = ui.state("ui_errors_each_list", {
	{ id = "row-1", label = "First row" },
	{ id = "row-1", label = "Duplicate row" },
	{ id = "row-2", label = "Second row" },
})

sessions.now:set({
	state = "ready",
	projects = {},
	devices = {},
	archived = {},
	chats = {
		{ id = "c1", title = "First chat", status = "idle", updated = 2 },
		{ id = "c2", title = "Second chat", status = "idle", updated = 1 },
	},
})
route.open_session("c1")

local function settled(value: any): any
	return {
		after = function(_self: any, ok: (any) -> ())
			ok(value)
		end,
	}
end

ToolDetail.fetch = function(blob_ref: string): any
	if blob_ref == "c/sparse" then
		return settled({
			kind = "output",
			lines = { [1] = "sparse-first", [10000000] = "sparse-third" },
			more = 0,
		})
	end
	if blob_ref == "output:c1/short-trunc" then
		return settled({
			kind = "output",
			lines = { "blob-cache-isolated" },
			more = 0,
		})
	end
	return settled({ kind = "output", lines = { "fetched-line" }, more = 0 })
end

local whole_calls = ui.state("ui_errors_whole_calls", "")
local missing_mode = ui.state("ui_errors_missing_mode", "both")

ToolDetail.fetch_output = function(chat: string, id: string, execution_key: string?): any
	whole_calls:set(`{whole_calls:peek()}{chat}/{id}/{execution_key or ""}\n`)
	if id == "short-trunc" then
		return settled({ kind = "output", text = "full-line-1\nfull-line-2\nfull-line-3\nfull-line-4\nfull-line-5", trimmed = false, exit_code = 0 })
	end
	if id == "exec-trunc#run-2" and execution_key == nil then
		return settled({ kind = "output", text = "unkeyed-hash-full", trimmed = false, exit_code = 0 })
	end
	if id == "exec-trunc" and execution_key == "run-2" then
		return settled({ kind = "output", text = "exec-full-head\nexec-full-tail", trimmed = false, exit_code = 1 })
	end
	return settled({ kind = "output", text = "other-full", trimmed = false, exit_code = 0 })
end

local nine_lines = "Exit code 1\nL1\nL2\nL3\nL4\nL5\nL6\nL7\nL8\nL9\n"

local TOOLS = {
	{
		kind = "exec",
		verb = "Ran",
		target = "missing id",
		output = "no-id-ok",
		output_truncated = true,
		output_lines = 99,
		chat = "c1",
	},
	{
		id = "short-trunc",
		kind = "exec",
		verb = "Ran",
		target = "short truncated",
		output = "short 1\nshort 2\nshort 3\nshort 4\n",
		output_truncated = true,
		output_lines = 120,
		chat = "c1",
	},
	{
		id = "exec-trunc#run-2",
		kind = "exec",
		verb = "Ran",
		target = "unkeyed hash id",
		output = "unkeyed-preview",
		output_truncated = true,
		output_lines = 40,
		chat = "c1",
	},
	{
		id = "exec-trunc",
		kind = "exec",
		verb = "Ran",
		target = "exec key truncated",
		output = nine_lines,
		output_truncated = true,
		output_lines = 50,
		chat = "c1",
		execution_key = "run-2",
		failed = true,
	},
	{
		id = "sparse-blob",
		kind = "exec",
		verb = "Ran",
		target = "sparse blob",
		output_ref = "c/sparse",
	},
	{
		id = "dup-tool",
		kind = "exec",
		verb = "Ran",
		target = "duplicate one",
		output = "dup-a",
	},
	{
		id = "dup-tool",
		kind = "exec",
		verb = "Ran",
		target = "duplicate two",
		output = "dup-b",
	},
	{
		id = "collision-blob",
		kind = "exec",
		verb = "Ran",
		target = "collision blob",
		output_ref = "output:c1/short-trunc",
	},
	{
		id = "bad-diff",
		kind = "edit",
		verb = "Edited",
		target = "malformed.rs",
		diff = { kind = "diff", path = "malformed.rs", lines = "not-a-table" :: any },
	},
}

local function second_tools(): { any }
	local mode = missing_mode:get()
	if mode == "second_only" then
		return {
			{
				kind = "exec",
				verb = "Ran",
				target = "missing second",
				output = "missing-second-output",
			},
		}
	end
	if mode == "identical_both" then
		return {
			{
				kind = "exec",
				verb = "Ran",
				target = "same anon",
				output = "same-anon-out",
			},
			{
				kind = "exec",
				verb = "Ran",
				target = "same anon",
				output = "same-anon-out",
			},
		}
	end
	if mode == "identical_one" then
		return {
			{
				kind = "exec",
				verb = "Ran",
				target = "same anon",
				output = "same-anon-out",
			},
		}
	end
	if mode == "same_sig_diff_output" then
		return {
			{
				kind = "exec",
				verb = "Ran",
				target = "same anon",
				output = "replaced-invocation-out",
			},
		}
	end
	if mode == "edit_inline_a" then
		return {
			{
				kind = "edit",
				verb = "Edited",
				target = "inline.rs",
				diff = {
					kind = "diff",
					path = "inline.rs",
					lines = {
						{ kind = "+", new = 1, text = "inline-diff-alpha" },
					},
				},
			},
		}
	end
	if mode == "edit_inline_b" then
		return {
			{
				kind = "edit",
				verb = "Edited",
				target = "inline.rs",
				diff = {
					kind = "diff",
					path = "inline.rs",
					lines = {
						{ kind = "+", new = 1, text = "inline-diff-beta" },
					},
				},
			},
		}
	end
	return {
		{
			kind = "exec",
			verb = "Ran",
			target = "other group missing id",
			output = "other-group-secret",
		},
		{
			kind = "exec",
			verb = "Ran",
			target = "missing second",
			output = "missing-second-output",
		},
	}
end

local dropdown_items = ui.computed(function(): { Dropdown.Item }
	if dropdown_empty_mode:get() then
		return {}
	end
	return {
		{ value = "dup", label = "First Choice", hint = "same-hint" },
		{ value = "dup", label = "Duplicate Choice", hint = "same-hint" },
		{ value = "braced", label = "Branch {uid}", description = "Path users/{uid}", hint = "scope/{uid}" },
	}
end)

local Strips = ui.component(function(): Node
	local tab_strip_offset = ui.use_state(0)
	local tab_strip_content = ui.ref()
	local dup_strip = TabStrip.new {
		key = "ui_errors_dup_tab",
		items = function(): { string }
			return { "t1", "t1", "t2" }
		end,
		width = function(): number
			return 80
		end,
		content = tab_strip_content,
		offset = tab_strip_offset,
		selected = function(): string?
			return "t1"
		end,
		face = function(id: string): Node
			return ui.text { id, literal = true }
		end,
		commit = function() end,
		h = 28,
		rounded = "$radius.lg",
	}
	return ui.column {
		w_full = true,
		gap = "$space.2",
		ui.div {
			relative = true,
			w_full = true,
			h = 40,
			session_tabs.Strip {
				window_x = function(): number
					return 0
				end,
				start = function(): number
					return 16
				end,
				right = function(): number
					return 16
				end,
			},
		},
		ui.div {
			relative = true,
			w_full = true,
			h = 40,
			session_tabs.Strip {},
		},
		ui.row {
			ref = tab_strip_content,
			gap = "$space.1",
			ui.each(dup_strip.order, function(id: string): Node
				return ui.text { `strip:{id}`, literal = true, class = "dup-strip-tab" }
			end, {
				key = function(id: string): string
					return id
				end,
				direction = "row",
			}),
		},
	}
end)

local dup_git_file_1 = GitChanges.file("src/dup_wrapped.luau", "modified", 1, 0)
local dup_git_file_2 = GitChanges.file("src/dup_wrapped.luau", "modified", 1, 0)
local dup_git_lines_1 = {
	{
		kind = "+",
		new = 1,
		text = "first-occ alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi omicron pi",
	},
	{
		kind = "hunk",
		text = "@@ -10,2 +10,2 @@ first_hunk",
	},
}
local dup_git_lines_2 = {
	{
		kind = "+",
		new = 1,
		text = "second-occ alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi omicron pi",
	},
}

return ui.scroll {
	w_full = true,
	h_full = true,
	ui.column {
		w_full = true,
		p = "$space.4",
		gap = "$space.4",
		Strips {},
		ui.row {
			gap = "$space.2",
			items = "center",
			Mark {
				name = function(): any
					return mark_name:get()
				end,
				size = 32,
			},
			Mark { name = "unknown-agent-mark", size = 32 },
		},
		Settings.Group {
			ProviderCard.InstallRow({ id = "acp.custom", name = "Custom Agent", mark = nil, manual = true }),
		},
		ui.row {
			gap = "$space.3",
			Dropdown {
				label = "Dup Dropdown",
				value = dropdown_value,
				items = dropdown_items,
				open_with = dropdown_open,
				search = "Filter choices…",
				empty = function(_q: string): any
					return nil
				end,
			},
			ModelPicker {
				label = "Dup Models",
				model = model_value,
				effort = effort_value,
				open_with = model_open,
				harnesses = {
					{ id = "claude", label = "Claude", mark = "claude" },
					{ id = "claude", label = "Claude Dup", mark = "claude" },
				},
				models = {
					{
						value = "claude/sonnet",
						label = "Sonnet",
						harness = "claude",
						provider = { id = "first-prov", name = "First Provider" },
					},
					{
						value = "claude/sonnet",
						label = "Sonnet Dup",
						harness = "claude",
						provider = { id = "second-prov", name = "Second Provider" },
					},
					{ value = "claude/opus", label = "Opus {uid}", harness = "claude" },
				},
				account_group = function(_harness: string, provider: string?)
					if provider == "first-prov" then
						return { name = "First Account Group", add = "Add account", on_add = function() end }
					end
					return { name = "Second Account Group", add = "Add account", on_add = function() end }
				end,
			},
		},
		Activity {
			key = "ui-errors-activity",
			tools = function()
				return TOOLS
			end,
		},
		ui.presence(function(): string?
			return activity_mount:get()
		end, function(): Node
			return Activity {
				key = "ui-errors-activity-two",
				tools = second_tools,
			}
		end, { w_full = true }),
		Settings.EachList(each_list, function(item: any): Node
			return ui.row {
				class = "each-list-row",
				h = 28,
				px = "$space.2",
				items = "center",
				ui.text { item.label, literal = true, text_size = "$font.size.sm" },
			}
		end, {
			key = function(item: any): string
				return item.id
			end,
			height = function(): number
				return 28
			end,
		}),
		ComposerAsk.Question {
			question = {
				header = "Decision {uid}",
				text = "Should users/{uid} sync on legacy devices?",
				options = {
					{ value = "a", label = "Keep users/{uid} path", detail = "Reads users/{uid} safely" },
				},
			},
			chosen = ask_chosen,
		},
		ComposerAsk.Approval {
			approval = {
				title = "Run command on {host}",
				command = "echo {uid}",
				cwd = "/tmp/{uid}",
				detail = "Touches {target}",
			},
		},
		ui.div {
			w = 260,
			h = 240,
			GitChanges.list {
				id = "ui-errors-git-list",
				bare = true,
				wrap = git_wrap,
				split = git_split,
				files = function()
					if git_files_mode:get() == "second_only" then
						return { dup_git_file_2 }
					end
					return { dup_git_file_1, dup_git_file_2 }
				end,
				lines = function(f: any)
					if f == dup_git_file_1 then
						return dup_git_lines_1
					end
					return dup_git_lines_2
				end,
			},
		},
	},
}
