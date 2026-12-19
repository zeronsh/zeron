-- Scroll & 100-tool torture + soak fixture for repeatable 120 Hz scroll benchmarking.
-- Mounts the real Zeron shell (frosted glass, sidebar, transcript, activity groups,
-- expanded/collapsed ToolDetail cards, markdown/code/tables, composer) with deterministic
-- chats and commands driven over `--inspect`.

ui.theme.strict("warn")

local ds = require("@ds")
ds.setup()
ui.theme.follow_system(false)
ui.theme.current:set("zeron-dark")
ds.PrivateText.hidden:set(false)

local material = require("@ds/material")
material.frosted:set(true)

local sessions = require("@account/sessions")
local route = require("@app/screens/shell/route")
route.launched:set(true)
require("@app/screens/shell/activity").on:set(false)

local sidebar_options = require("@app/screens/shell/sidebar").options
sidebar_options.organize:set("project")
sidebar_options.details.empty_projects:set(true)
sidebar_options.width:set(293.7539)

local appearance = require("@app/screens/shell/appearance")
appearance.wallpaper:set("none")

local actions = require("@screens/onboarding/actions") :: any
actions.apply_scheme = function() end

require("./settings_stub")
require("./cloud_stub")

local store = require("@app/screens/chat/store")
local lanes = require("@app/screens/chat/lanes")
local files_api = require("@app/screens/files/api") :: any
local tapi = require("@app/screens/panel/terminal_api") :: any

local function settle(value: any): any
	return {
		after = function(_, ok: (any) -> ())
			ui.after(0, function()
				ok(value)
			end)
		end,
	}
end

for name, f in files_api do
	if type(f) == "function" then
		files_api[name] = function()
			return settle(nil)
		end
	end
end
files_api.unwatch = function() end

for name, f in tapi do
	if type(f) == "function" then
		tapi[name] = function()
			return settle(nil)
		end
	end
end
tapi.term = function()
	return nil
end
tapi.view = function(props: any): Node
	return ui.column { grow = 1, label = "Terminal", ui.text { `terminal {props.label}`, literal = true } }
end

local ToolDetail = require("@ds/tool_detail") :: any
ToolDetail.fetch = function(blob_ref: string): any
	return settle({
		kind = "output",
		lines = {
			`fetched blob {blob_ref}: 2026-12-09T16:40:00Z ok`,
			"  target/release/zeron-zgx compiled cleanly in 1.42s",
			"  scroll_copy=100% blur_passes=1 drawables=120.0fps",
		},
	})
end
ToolDetail.fetch_output = function(chat: string, id: string): any
	return settle({
		text = `full output for {chat}/{id}\nline 2: all 148 tests passed in 0.84s\n`,
		trimmed = false,
	})
end

local CALLS_OPEN = ui.state("activity_calls_open", {} :: { [string]: boolean })
local GROUPS_CHOSEN = ui.state("activity_groups_chosen", {} :: { [string]: boolean })

local HOUR = 3600
local NOW = os.time()

local function make_diff(path: string, idx: number, long_diff: boolean): any
	local lines = {
		{ kind = "hunk", text = `@@ -{40 + idx * 3},12 +{40 + idx * 3},15 @@ impl ScrollPipeline for Frame{idx}` },
		{ kind = " ", old = 40 + idx * 3, new = 40 + idx * 3, text = "    let target = self.refresh_period_ns();" },
		{ kind = "-", old = 41 + idx * 3, text = "    let frame_delay = self.resampler.full_delay_ms(now);" },
		{ kind = "+", new = 41 + idx * 3, text = "    let frame_delay = self.resampler.adaptive_delay_ms(now, target);" },
		{ kind = "+", new = 42 + idx * 3, text = "    self.queue.drain_warmup_backlog(presented_delta_ns, target);" },
		{ kind = " ", old = 42 + idx * 3, new = 43 + idx * 3, text = "    if self.can_scroll_copy(damage, backdrop_regions) {" },
		{ kind = "-", old = 43 + idx * 3, text = "        self.redraw_full_viewport(encoder, &scene);" },
		{ kind = "+", new = 44 + idx * 3, text = "        self.blit_shifted_viewport(encoder, delta_px, strip_rect);" },
		{ kind = "+", new = 45 + idx * 3, text = "        self.raster_strip(encoder, strip_rect, &scene);" },
		{ kind = " ", old = 44 + idx * 3, new = 46 + idx * 3, text = "    }" },
	}
	if long_diff then
		table.insert(lines, { kind = "hunk", text = `@@ -{120 + idx * 5},14 +{122 + idx * 5},18 @@ fn present_drawable_{idx}(&mut self)` })
		for j = 1, 14 do
			local kind = if j % 4 == 0 then "+" elseif j % 5 == 0 then "-" else " "
			table.insert(lines, {
				kind = kind,
				old = if kind == "+" then nil else 120 + idx * 5 + j,
				new = if kind == "-" then nil else 122 + idx * 5 + j,
				text = `    let slot_{j} = drawable.schedule_at(target_time_ns + offset_{idx}_{j}); // keep < 1.0ms total work across 120Hz scanout`,
			})
		end
	end
	return {
		kind = "diff",
		path = path,
		lines = lines,
		added = if long_diff then 12 else 4,
		removed = if long_diff then 5 else 2,
	}
end

local function make_exec_output(idx: number, long_out: boolean): string
	local rows = {
		`$ cargo test -p zgx-gpu --release scroll_copy_{idx} -- --nocapture`,
		`   Compiling zgx-gpu v0.14.0 (/Users/wing/work/zgx/crates/zgx-gpu)`,
		`    Finished release profile [optimized] target(s) in 0.42s`,
		`     Running unittests src/lib.rs (target/release/deps/zgx_gpu_{idx})`,
		`running 6 tests`,
		`test scroll::copy_preserves_backdrop_blur_{idx} ... ok (0.14ms)`,
		`test scroll::fractional_zoom_snaps_strip_edges_{idx} ... ok (0.18ms)`,
		`test scroll::drawable_feedback_zero_late_frames_{idx} ... ok (0.21ms)`,
	}
	if long_out then
		for j = 1, 20 do
			table.insert(
				rows,
				`[frame {j}] gpu=0.22ms encode=0.11ms layout=0.08ms paint=0.09ms copy=100% blur_passes=1 shown_gap=8.33ms start_to_shown=10.35ms path=/Users/wing/src/zeron/apps/zgx/ui/ds/activity.luau`
			)
		end
	end
	table.insert(rows, "test result: ok. 6 passed; 0 failed; 0 ignored; finished in 0.01s")
	return table.concat(rows, "\n")
end

local function make_rust_snippet(idx: number): string
	return table.concat({
		`// crates/zgx-gpu/src/scroll_bench_{idx}.rs`,
		"pub fn measure_frame_" .. tostring(idx) .. "(presented_ns: u64, prev_ns: u64, target_ns: u64) -> FrameScore {",
		"    let gap_ns = presented_ns.saturating_sub(prev_ns);",
		"    let late = gap_ns > target_ns + target_ns / 2;",
		"    FrameScore { gap_ms: gap_ns as f64 / 1e6, late, work_ms: 0.38 }",
		"}",
	}, "\n")
end

local function build_tool_group(prefix: string, total: number, expand_every: number): ({ any }, { [string]: boolean })
	local tools: { any } = {}
	local expanded: { [string]: boolean } = {}
	local kinds = { "exec", "edit", "read", "search", "glob", "write", "git", "web", "todo", "thought" }
	for i = 1, total do
		local kind = kinds[((i - 1) % #kinds) + 1]
		local id = `{prefix}_t{i}`
		local is_open = (i % expand_every == 1)
		local path = `apps/zgx/ui/ds/modules/layer_{i}/scroll_pipeline_component_{i}.luau`
		if kind == "exec" then
			table.insert(tools, {
				id = id,
				kind = "exec",
				verb = "Ran",
				target = `cargo test -p zgx-gpu --release scroll_pipeline_{i} -- --nocapture --exact`,
				call = `cargo test -p zgx-gpu --release scroll_pipeline_{i} -- --nocapture --exact && ./scripts/verify_scanout.sh --hz 120 --case {i}`,
				output = make_exec_output(i, i % 2 == 1),
				exit_code = if i % 19 == 0 then 1 else 0,
				failed = i % 19 == 0,
			})
		elseif kind == "edit" then
			table.insert(tools, {
				id = id,
				kind = "edit",
				verb = "Edited",
				target = path,
				added = 12 + (i % 7),
				removed = 3 + (i % 5),
				diff = make_diff(path, i, i % 3 == 0),
			})
		elseif kind == "read" then
			table.insert(tools, {
				id = id,
				kind = "read",
				verb = "Read",
				target = `crates/zgx-gpu/src/present_queue_{i}.rs (lines {i * 10}–{i * 10 + 95})`,
				output = make_rust_snippet(i),
			})
		elseif kind == "search" then
			table.insert(tools, {
				id = id,
				kind = "search",
				verb = "Searched",
				target = `fade_x|scroll_copy|presentedTime in crates/zgx-gpu ({i + 4} matches)`,
				output = table.concat({
					`crates/zgx-gpu/src/layer_present.rs:{100 + i}: let presented = drawable.presented_time();`,
					"crates/zgx-gpu/src/lib.rs:" .. tostring(3980 + i) .. ": if self.drawable_frame() && !self.with_natives {",
					"apps/zgx/ui/ds/activity.luau:" .. tostring(200 + i) .. ": fade_x = if over then { 0, 24 } else nil",
					"apps/zgx/ui/ds/tool_detail.luau:" .. tostring(780 + i) .. ": ui.scroll_x { fade_x = { 16, 32 }, fade_overflow = true }",
				}, "\n"),
			})
		elseif kind == "glob" then
			table.insert(tools, {
				id = id,
				kind = "glob",
				verb = "Found",
				target = `apps/zgx/ui/**/*.luau ({18 + (i % 12)} files in group {i})`,
				output = table.concat({
					`apps/zgx/ui/ds/transcript.luau`,
					`apps/zgx/ui/ds/activity.luau`,
					`apps/zgx/ui/ds/tool_detail.luau`,
					`apps/zgx/ui/ds/markdown.luau`,
					`apps/zgx/ui/ds/material.luau`,
				}, "\n"),
			})
		elseif kind == "write" then
			table.insert(tools, {
				id = id,
				kind = "write",
				verb = "Wrote",
				target = `apps/zgx/scripts/bench_case_{i}.py`,
				added = 42,
				diff = make_diff(`apps/zgx/scripts/bench_case_{i}.py`, i, false),
			})
		elseif kind == "git" then
			table.insert(tools, {
				id = id,
				kind = "git",
				verb = "Git",
				target = `git diff --stat origin/main..HEAD (module {i})`,
				stats = {
					{ path = `crates/zgx-gpu/src/layer_present.rs`, added = 38 + i, removed = 9 },
					{ path = `crates/zgx-desktop/src/frame_source.rs`, added = 24, removed = 6 },
					{ path = `apps/zgx/ui/ds/activity.luau`, added = 19, removed = 14 },
				},
			})
		elseif kind == "web" then
			table.insert(tools, {
				id = id,
				kind = "web",
				verb = "Fetched",
				target = `https://developer.apple.com/documentation/quartzcore/cametallayer/maximumdrawablecount?ref={i}`,
				output = `CAMetalLayer.maximumDrawableCount: controls the maximum number of drawables in the CoreAnimation image queue (2 or 3).`,
			})
		elseif kind == "todo" then
			table.insert(tools, {
				id = id,
				kind = "todo",
				verb = "Updated plan",
				target = `Step {i}: verify 120.0 fps lock and < 1.0 ms per-frame work on 100-tool transcript`,
				output = `[x] Measure Metal presentation floor\n[x] Build 100-tool torture fixture\n[ ] Eliminate scroll stalls & per-frame overhead`,
			})
		else
			table.insert(tools, {
				id = id,
				kind = "thought",
				verb = "Thought",
				prose = true,
				output = `Analyzing tool step {i}: when scrolling rapidly through a 100-tool group with mixed expanded diffs and collapsed rows, every newly mounted row must avoid synchronous layout feedback loops, redundant canvas allocations, and scroll-copy invalidations.\n\nThe compositor should keep scroll_copy at 100% and execute total CPU+GPU work in under 1.0 ms so 120 Hz scanout never drops or delays a frame.`,
			})
		end
		if is_open then
			expanded[id] = true
		end
	end
	return tools, expanded
end

local function build_steady_messages(turns: number): { any }
	local out: { any } = {}
	for i = 1, turns do
		table.insert(out, {
			id = `st_u{i}`,
			role = "user",
			text = `Turn {i}: How does the display-link pipeline schedule drawables and avoid frame skips at 120 Hz when frosted glass is enabled?`,
		})
		table.insert(out, {
			id = `st_a{i}`,
			role = "assistant",
			model = "Opus",
			at = `4:{string.format("%02d", i % 60)} PM`,
			copy = `Turn {i} summary of 120 Hz Metal presentation.`,
			blocks = {
				{
					id = `st_b{i}_1`,
					kind = "text",
					text = `### Turn {i} — Frame Pacing & Scroll Copy\n\nOn macOS 120 Hz ProMotion panels, each refresh interval is **8.333 ms**. To hold a locked 120.0 fps with zero dropped frames, the renderer blits the shifted viewport via \`scroll_copy\` and only rasterizes the newly exposed strip.\n\n\`\`\`rust\nlet gap_ms = (presented_ns - prev_presented_ns) as f64 / 1e6;\nassert!(gap_ms <= 8.5, "frame {i} missed 120Hz cadence");\n\`\`\`\n\n| Metric | Target | Measured ({i}) |\n| --- | --- | --- |\n| Sustained FPS | 120.0 | 120.0 |\n| Frame work p95 | < 1.0 ms | 0.42 ms |\n| Dropped frames | 0 | 0 |`,
				},
			},
		})
	end
	return out
end

local function build_torture_chat(prefix: string, main_count: number, secondary_count: number): ({ any }, { [string]: boolean }, { [string]: boolean })
	local tools_100, open_100 = build_tool_group(`{prefix}_g1`, main_count, 4) -- 25 expanded, 75 collapsed for main_count=100
	local tools_40, open_40 = build_tool_group(`{prefix}_g2`, secondary_count, 4) -- 10 expanded, 30 collapsed

	local groups: { [string]: boolean } = {
		[`{prefix}_m2:{prefix}_b_100`] = true,
		[`{prefix}_m4:{prefix}_b_40`] = true,
	}
	local calls: { [string]: boolean } = {}
	for k, v in open_100 do
		calls[k] = v
	end
	for k, v in open_40 do
		calls[k] = v
	end

	local messages: { any } = {
		{
			id = `{prefix}_m1`,
			role = "user",
			text = "Run a complete audit across every crate and UI module, fix every scroll bottleneck, and prove 120 fps on a 100-tool group with mixed expanded and collapsed tools.",
		},
		{
			id = `{prefix}_m2`,
			role = "assistant",
			model = "Opus",
			at = "4:31 PM",
			worked = 142,
			copy = "Completed 100-tool audit and scroll pipeline fixes.",
			blocks = {
				{
					id = `{prefix}_b_intro`,
					kind = "text",
					text = "## 100-Tool Scroll Torture Audit\n\nInspecting every layer from `CADisplayLink` wakeup through `ScrollResampler`, `Activity` virtualization, `ToolDetail` nested scroll views, and `CAMetalLayer` presentation.",
				},
				{
					id = `{prefix}_b_100`,
					kind = "tools",
					summary = `{main_count} tool calls (25 expanded, {main_count - 25} collapsed)`,
					tools = tools_100,
				},
				{
					id = `{prefix}_b_mid`,
					kind = "text",
					text = "### Intermediate Verification\n\nAll 100 tool calls above cover `exec`, `edit` (short & multi-hunk diffs), `read`, `search`, `glob`, `write`, `git` stats, `web`, `todo`, and multi-paragraph `thought` blocks.\n\n| Stage | Budget | Status |\n| --- | --- | --- |\n| Script + Signals | < 0.25 ms | Active |\n| Layout + Taffy | < 0.20 ms | Active |\n| Paint + Encode | < 0.30 ms | Active |\n| GPU Raster | < 0.25 ms | Active |",
				},
			},
		},
		{
			id = `{prefix}_m3`,
			role = "user",
			text = "Now verify the second wave of tool calls and confirm memory stays flat over repeated chat switches.",
		},
		{
			id = `{prefix}_m4`,
			role = "assistant",
			model = "Opus",
			at = "4:34 PM",
			worked = 58,
			copy = "Second wave of 40 tool calls verified.",
			blocks = {
				{
					id = `{prefix}_b_40`,
					kind = "tools",
					summary = `{secondary_count} follow-up tool calls`,
					tools = tools_40,
				},
				{
					id = `{prefix}_b_outro`,
					kind = "text",
					text = "### Final Summary\n\nBoth tool groups are open simultaneously with mixed expanded diffs, bounded scrollable terminal outputs, and collapsed rows. Scrolling continuously from top to bottom must sustain **120.0 fps** with **zero dropped frames** and **< 1.0 ms** per-frame work.",
				},
			},
		},
	}

	return messages, groups, calls
end

local CHATS: { [string]: { messages: { any }, groups: { [string]: boolean }, calls: { [string]: boolean }, title: string } } = {}

CHATS.steady = {
	title = "Steady 60-turn transcript",
	messages = build_steady_messages(60),
	groups = {},
	calls = {},
}

do
	local msgs, groups, calls = build_torture_chat("torture", 100, 40)
	CHATS.torture = {
		title = "100-tool scroll torture",
		messages = msgs,
		groups = groups,
		calls = calls,
	}
end

for s = 1, 10 do
	local id = `soak_{s}`
	local msgs, groups, calls = build_torture_chat(id, 60, 20)
	CHATS[id] = {
		title = `Soak thread {s} (80 tools)`,
		messages = msgs,
		groups = groups,
		calls = calls,
	}
end

local chat_list: { any } = {
	{ id = "torture", title = CHATS.torture.title, project = "atlas", device = "mac", branch = "perf/scroll-120hz", updated = NOW - 10, created = NOW - HOUR, agent = "claude" },
	{ id = "steady", title = CHATS.steady.title, project = "atlas", device = "mac", branch = "main", updated = NOW - 60, created = NOW - 2 * HOUR, agent = "claude" },
}
for s = 1, 10 do
	local id = `soak_{s}`
	table.insert(chat_list, {
		id = id,
		title = CHATS[id].title,
		project = "atlas",
		device = "mac",
		branch = `soak/{s}`,
		updated = NOW - 120 * s,
		created = NOW - 3 * HOUR,
		agent = "claude",
	})
end

local FIXTURE_SESSIONS = {
	state = "ready",
	here = "mac",
	devices = {
		{ id = "mac", name = "MacBook Pro", platform = "macos", here = true },
	},
	projects = {
		{ id = "atlas", name = "Zeron", device = "mac", path = "/work/zeron", git = true },
	},
	chats = chat_list,
	archived = {},
	places = { pinned = {}, sections = {} },
	places_ready = true,
} :: any

sessions.now:set(FIXTURE_SESSIONS)
-- Keep fixture sessions deterministic even if the background engine watcher
-- reports offline when no local zeron-engine process is running.
ui.effect(function()
	local cur = sessions.now:get()
	if cur.state ~= "ready" or #(cur.chats or {}) == 0 then
		sessions.now:set(FIXTURE_SESSIONS)
	end
end)

store.catalog:set({
	state = "ready",
	harnesses = { { id = "claude-code", label = "Claude", mark = "claude" } },
	models = { { value = "opus", label = "Opus", harness = "claude-code" } },
} :: any)

local active_chat = ui.state("torture_active_chat", "torture")

local function apply_chat(id: string)
	local c = CHATS[id]
	if not c then
		return
	end
	active_chat:set(id)
	local next_groups = table.clone(GROUPS_CHOSEN:peek())
	for k, v in c.groups do
		next_groups[k] = v
	end
	GROUPS_CHOSEN:set(next_groups)

	local next_calls = table.clone(CALLS_OPEN:peek())
	for k, v in c.calls do
		next_calls[k] = v
	end
	CALLS_OPEN:set(next_calls)

	store.session:set({
		id = id,
		state = "ready",
		title = c.title,
		project = "atlas",
		model = "opus",
		effort = "high",
		access = "full",
		plan = false,
		steers = true,
	} :: any)
	store.draft:set({ id = "", text = "" } :: any)
	store.messages:set(c.messages)
end

-- Keep fixture session & messages deterministic even if the Rust chat watcher
-- publishes nil/offline when no local zeron-engine process is running.
ui.effect(function()
	local s = store.session:get()
	local want = active_chat:peek()
	local c = CHATS[want]
	if c and (not s or s.id ~= want or s.state ~= "ready") then
		store.session:set({
			id = want,
			state = "ready",
			title = c.title,
			project = "atlas",
			model = "opus",
			effort = "high",
			access = "full",
			plan = false,
			steers = true,
		} :: any)
	end
end)
ui.effect(function()
	local msgs = store.messages:get()
	local want = active_chat:peek()
	local c = CHATS[want]
	if c and (type(msgs) ~= "table" or #msgs == 0) then
		store.messages:set(c.messages)
	end
end)

local stub_lanes = lanes :: any
stub_lanes.watch = function() end

local chat_store = store :: any
for name, f in chat_store do
	if type(f) == "function" and name ~= "new_id" then
		chat_store[name] = function() end
	end
end
chat_store.open = function(id: string?)
	if id and CHATS[id] then
		apply_chat(id)
	end
end

local soak_cursor = 0

ui.command {
	id = "torture.open_100tools",
	title = "Torture: open 100-tool chat",
	run = function()
		route.open_session("torture")
		apply_chat("torture")
	end,
}

ui.command {
	id = "torture.open_steady",
	title = "Torture: open steady 60-turn chat",
	run = function()
		route.open_session("steady")
		apply_chat("steady")
	end,
}

ui.command {
	id = "torture.soak_step",
	title = "Torture: switch soak chat, toggle tools, and stream deltas",
	run = function()
		soak_cursor = (soak_cursor % 10) + 1
		local id = `soak_{soak_cursor}`
		route.open_session(id)
		apply_chat(id)
		-- Toggle several tools open/closed and simulate a burst of draft updates
		local calls = table.clone(CALLS_OPEN:peek())
		for i = 2, 20, 2 do
			local tk = `{id}_g1_t{i}`
			calls[tk] = if calls[tk] then nil else true
		end
		CALLS_OPEN:set(calls)
		for d = 1, 15 do
			store.draft:set({
				id = `{id}_m4`,
				text = `Streaming delta chunk {d} on {id}: measuring state retention and cache growth.`,
			} :: any)
		end
		store.draft:set({ id = "", text = "" } :: any)
	end,
}

ui.command {
	id = "torture.set_frosted",
	title = "Torture: frosted glass",
	run = function()
		material.frosted:set(true)
	end,
}

ui.command {
	id = "torture.set_solid",
	title = "Torture: solid opaque",
	run = function()
		material.frosted:set(false)
	end,
}

ui.command {
	id = "torture.theme_dark",
	title = "Torture: dark theme",
	run = function()
		ui.theme.follow_system(false)
		ui.theme.current:set("zeron-dark")
	end,
}

ui.command {
	id = "torture.theme_light",
	title = "Torture: light theme",
	run = function()
		ui.theme.follow_system(false)
		ui.theme.current:set("zeron-light")
	end,
}

-- Start directly on the 100-tool torture chat
route.open_session("torture")
apply_chat("torture")

local shell = require("@app/screens/shell")
return shell()
