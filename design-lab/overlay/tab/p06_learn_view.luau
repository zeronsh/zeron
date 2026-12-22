--!nonstrict
-- Learn (lane 06, audit 017): the view of tab/p06_learn.luau. One hub, two
-- places: the gallery's Learn tab (beside Designs and Library) and the
-- editor's Help sheet (Command palette, Help, "Learn Design Lab").
--
--   list    the lessons, filtered by category (pills, as the format's "Tutorial
--           categories"); Up and Down move between them, Enter opens one
--   lesson  a step: what to do, the sample to try it on (its own undo, redo
--           and reset), a drawn demonstration with Play, Pause and Replay,
--           Previous and Next; Esc goes back to the list; the last step
--           offers Replay lesson
--
-- Every change is to the lesson's private sample (tab/p06_learn.luau): no
-- source, edit, prefs or file is touched. Demos are drawn here, frame by
-- frame; nothing is fetched or opened.
--
-- `make(ui, ds)`: ds (the design-system pieces) defaults to @ds; tests pass
-- their own doubles of both and drive the real callbacks.
local Learn = require("./p06_learn")

type Node = any

local ICONS = {
	back = '<path d="M15 18l-6-6 6-6"/>',
	next = '<path d="M9 18l6-6-6-6"/>',
	play = '<path d="M7 5v14l11-7z"/>',
	pause = '<path d="M8 5v14M16 5v14"/>',
	replay = '<path d="M3 12a9 9 0 1 0 3-6.7L3 8"/><path d="M3 3v5h5"/>',
	check = '<path d="M5 12l5 5L20 7"/>',
	undo = '<path d="M9 14L4 9l5-5"/><path d="M4 9h10a6 6 0 0 1 0 12h-3"/>',
	redo = '<path d="M15 14l5-5-5-5"/><path d="M20 9H10a6 6 0 0 0 0 12h3"/>',
	learn = '<path d="M2 9l10-5 10 5-10 5z"/><path d="M6 11v5c3 2 9 2 12 0v-5"/>',
	close = '<path d="M6 6l12 12M18 6L6 18"/>',
}

local function default_ds(): any
	return {
		control = require("@ds/control"),
		Button = require("@ds/button"),
		Text = require("@ds/text"),
		Kbd = require("@ds/kbd"),
		Steps = require("@ds/steps"),
	}
end

return function(ui: any, ds: any?): any
	-- (the design system is loaded when the hub is first drawn: a closed
	-- editor sheet needs none of it)
	local D = setmetatable({}, {
		__index = function(t: any, k: string): any
			local real = ds or default_ds()
			for name, v in real do
				rawset(t, name, v)
			end
			return rawget(t, k)
		end,
	})
	local V = {}

	local function icon(name: string, size: number?): Node
		local s = size or 14
		return ui.svg {
			code = `<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">{ICONS[name] or ""}</svg>`,
			w = s,
			h = s,
			tint = "currentColor",
			label = "",
		}
	end
	V.icon = icon

	-- A control in the hub that says when it has focus (ctl.btn: its id and
	-- what pressing it does), so the editor sheet can press it on Enter or
	-- Space itself: the editor behind would otherwise take those (the DS
	-- buttons are not the editor's, which only knows its own).
	local function tracked(ctl: any, p: any): any
		local id, press = p.id, p.on_click
		local f0, b0 = p.on_focus, p.on_blur
		p.on_focus = function(...)
			ctl.btn = { id = id, press = press }
			if f0 then
				f0(...)
			end
		end
		p.on_blur = function(...)
			if ctl.btn and ctl.btn.id == id then
				ctl.btn = nil
			end
			if b0 then
				b0(...)
			end
		end
		return p
	end
	V.tracked = tracked

	-- ── drawing the sample and the demonstration ────────────────────────

	-- Shapes (Learn.demo's or a sample's nodes made into them) at scale k.
	local function paint(c: any, shapes: { any }, k: number)
		for _, sh in shapes do
			local x, y, w, h = sh.x * k, sh.y * k, (sh.w or 0) * k, (sh.h or 0) * k
			local alpha = if sh.opacity and sh.opacity < 1 then string.format("%02x", math.floor(255 * math.clamp(sh.opacity, 0, 1))) else ""
			if sh.kind == "rect" then
				if w > 0 and h > 0 then
					c:rect(x, y, w, h, sh.fill .. alpha, (sh.radius or 0) * k)
					if sh.stroke then
						c:stroke(ui.path():rect(x, y, w, h), sh.stroke, 1.5)
					end
				end
			elseif sh.kind == "ellipse" then
				c:fill(ui.path():ellipse(x, y, w, h), sh.fill)
			elseif sh.kind == "text" then
				if sh.label and sh.label ~= "" then
					c:text(sh.label, x, y, { size = (sh.size or 13) * k, weight = 600, color = sh.fill or Learn.COLORS.ink, baseline = "middle" })
				end
			elseif sh.kind == "select" then
				c:stroke(ui.path():rect(x - 1, y - 1, w + 2, h + 2), Learn.COLORS.blue, 1.5)
				for _, p in { { x, y }, { x + w, y }, { x, y + h }, { x + w, y + h } } do
					c:rect(p[1] - 3, p[2] - 3, 6, 6, Learn.COLORS.paper, 1)
					c:stroke(ui.path():rect(p[1] - 3, p[2] - 3, 6, 6), Learn.COLORS.blue, 1)
				end
			elseif sh.kind == "cursor" then
				local p = ui.path():move(x, y):line(x, y + 14 * k):line(x + 4 * k, y + 10 * k):line(x + 10 * k, y + 10 * k):close()
				c:fill(p, Learn.COLORS.ink)
				c:stroke(p, Learn.COLORS.paper, 1)
			end
		end
	end
	V.paint = paint

	-- A sample's nodes as shapes, its selection outlined.
	function V.shapes(sample: any): { any }
		local out = {}
		local sel = nil
		for _, n in sample.nodes do
			if n.kind == "group" then
				if sample.sel == n.id then
					sel = n
				end
				table.insert(out, { kind = "text", x = n.x, y = n.y - 7, label = n.label, fill = Learn.COLORS.blue, size = 9 })
				continue
			end
			local fill = Learn.fill(sample, n)
			local label = Learn.label(sample, n)
			if n.kind == "text" then
				table.insert(out, { kind = "text", x = n.x, y = n.y + n.h / 2, label = label, fill = fill })
			else
				table.insert(out, {
					kind = "rect", x = n.x, y = n.y, w = n.w, h = n.h, fill = fill, radius = Learn.radius(sample, n),
					stroke = if n.main then Learn.COLORS.violet elseif n.kind == "frame" then Learn.COLORS.card else nil,
				})
				if label and n.kind ~= "frame" then
					local on = if n.kind == "card" then Learn.COLORS.ink else Learn.COLORS.paper
					table.insert(out, { kind = "text", x = n.x + 8, y = if n.kind == "card" then n.y + n.h - 12 else n.y + n.h / 2, label = label, fill = on, size = 11 })
				end
				if n.kind == "card" then
					table.insert(out, { kind = "rect", x = n.x + 6, y = n.y + 6, w = n.w - 12, h = n.h - 30, fill = Learn.COLORS.paper .. "cc", radius = math.max(0, Learn.radius(sample, n) - 2) })
				end
			end
			if sample.sel == n.id then
				sel = n
			end
		end
		if sel then
			table.insert(out, { kind = "select", x = sel.x, y = sel.y, w = sel.w, h = sel.h })
		end
		return out
	end

	-- ── the lesson ──────────────────────────────────────────────────────
	-- `fit()`: Learn.fit of the room the hub has now (sample and demo scale).
	-- `focus_later(el)`: focus once the host has mounted it, unless the hub
	-- is gone by then.

	local function lesson_view(id: string, back: () -> (), ctl: any, fit: () -> any, hub: any): Node
		local s = Learn.session(id)
		ctl.session = s
		local rev = ui.use_state(0) -- the sample or the step moved
		local frame = ui.use_state(0) -- the demonstration's frame
		local playing = ui.use_state(false)
		local gen = 0 -- (a Replay, Pause or close stops the older timer)
		local function bump()
			rev:set(rev:peek() + 1)
		end
		local function tick(g: number)
			if g ~= gen or not playing:peek() then
				return
			end
			local f = frame:peek() + 1
			if f >= Learn.frames() then
				frame:set(Learn.frames())
				playing:set(false)
				return
			end
			frame:set(f)
			ui.after(Learn.TICK_MS, function()
				tick(g)
			end)
		end
		local function play()
			gen += 1
			if frame:peek() >= Learn.frames() then
				frame:set(0)
			end
			playing:set(true)
			local g = gen
			ui.after(Learn.TICK_MS, function()
				tick(g)
			end)
		end
		local function pause()
			gen += 1
			playing:set(false)
		end
		local function replay_demo()
			gen += 1
			frame:set(0)
			play()
		end
		local function toggle()
			if playing:peek() then
				pause()
			else
				play()
			end
		end
		local function act(aid: string)
			if Learn.act(s, aid) then
				bump()
			end
		end
		local function go(fn: (any) -> boolean)
			if fn(s) then
				pause()
				frame:set(0)
				bump()
			end
		end
		local function replay_lesson()
			Learn.reset(s)
			pause()
			frame:set(0)
			bump()
		end
		ctl.act, ctl.toggle, ctl.replay_demo, ctl.replay_lesson = act, toggle, replay_demo, replay_lesson
		ctl.frame, ctl.playing, ctl.rev = frame, playing, rev
		ctl.undo = function()
			if Learn.undo(s) then
				bump()
			end
		end
		ctl.redo = function()
			if Learn.redo(s) then
				bump()
			end
		end
		ctl.next = function()
			go(Learn.next)
		end
		ctl.prev = function()
			go(Learn.prev)
		end
		ctl.key = function(k: any): boolean
			local aid = Learn.key_action(s, k)
			if aid then
				act(aid)
				return true
			end
			if k.cmd or k.ctrl or k.alt or k.shift then
				return false
			end
			local key = k.key
			if key == "PageDown" then
				ctl.next()
				return true
			elseif key == "PageUp" then
				ctl.prev()
				return true
			elseif key == "k" or key == "K" then
				toggle()
				return true
			elseif key == "Home" then
				replay_demo()
				return true
			end
			return false
		end
		ui.on_cleanup(function()
			gen += 1 -- the timer stops with the lesson (and with the sheet)
		end)

		local function k(): number
			return fit().sample_k
		end
		local function step(): any
			rev:get()
			return Learn.step(s)
		end
		local function caption(text: any, tone: string?): Node
			return D.Text { text, style = "caption", tone = tone or "tertiary" }
		end
		local function sw(): number
			return math.floor(Learn.DEMO_W * k())
		end
		local function sh(): number
			return math.floor(Learn.DEMO_H * k())
		end

		local stage = ui.div {
			id = "learn-sample",
			label = "Sample",
			w = sw,
			h = sh,
			shrink = 0,
			rounded = "$radius.md",
			bg = "$zeron.secondary.bg",
			overflow = "hidden",
			on_press = function(e: any)
				-- (drawn and hit with the same scale)
				local kk = k()
				if e and e.local_x and Learn.pick(s, e.local_x / kk, e.local_y / kk) then
					bump()
				end
			end,
			ui.canvas {
				w = sw,
				h = sh,
				draw = function(c: any)
					rev:get()
					paint(c, V.shapes(s.sample), k())
				end,
			},
		}

		local actions = ui.presence(function(): string
			rev:get()
			return `{s.step}`
		end, function(_: string): Node
			local st = Learn.step(s)
			local row: any = { id = "learn-actions", w_full = true, gap = "$space.2", items = "center", flex_wrap = true }
			for _, a in st.actions do
				local kids: any = {
					id = `learn-act-{a.id}`,
					tone = "secondary",
					size = "sm",
					label = a.label,
					on_click = function()
						act(a.id)
					end,
				}
				if a.swatch then
					table.insert(kids, ui.div { w = 12, h = 12, rounded = "$radius.full", bg = a.swatch })
				end
				table.insert(kids, ui.text { a.label })
				if a.keys then
					table.insert(kids, D.Kbd { keys = if a.keys == "ArrowLeft" then "Left" elseif a.keys == "ArrowRight" then "Right" else a.keys, tone = "quiet" })
				end
				table.insert(row, D.Button(tracked(hub, kids)))
			end
			local hint = st.hint
			for _, a in st.actions do
				hint = hint or a.hint
			end
			if hint then
				table.insert(row, ui.row { gap = "$space.1", items = "center", caption("In the editor"), D.Kbd { keys = hint, tone = "quiet" } })
			end
			return ui.row(row)
		end, { w_full = true })

		local history = ui.row {
			w_full = true,
			gap = "$space.1",
			items = "center",
			flex_wrap = true,
			D.Button(tracked(hub, { id = "learn-undo", tone = "ghost", size = "sm", label = "Undo on the sample", on_click = ctl.undo, icon("undo"), ui.text { "Undo" } })),
			D.Button(tracked(hub, { id = "learn-redo", tone = "ghost", size = "sm", label = "Redo on the sample", on_click = ctl.redo, icon("redo"), ui.text { "Redo" } })),
			D.Button(tracked(hub, { id = "learn-reset", tone = "ghost", size = "sm", label = "Start the sample over", on_click = replay_lesson, icon("replay"), ui.text { "Start over" } })),
			ui.div { grow = 1 },
			ui.show(function(): boolean
				rev:get()
				return s.done[s.step] == true
			end, ui.row { id = "learn-done", gap = "$space.1", items = "center", color = "$accent.text", icon("check", 14), D.Text { "Done", style = "label", tone = "accent" } }),
		}

		local function dw(): number
			return math.floor(Learn.DEMO_W * fit().demo_k)
		end
		local function dh(): number
			return math.floor(Learn.DEMO_H * fit().demo_k)
		end
		local demo = ui.column {
			id = "learn-demo",
			gap = "$space.2",
			shrink = 0,
			ui.div {
				w = dw,
				h = dh,
				rounded = "$radius.md",
				bg = "$zeron.secondary.bg",
				overflow = "hidden",
				label = `Demo: {s.lesson.title}`,
				ui.canvas {
					w = dw,
					h = dh,
					draw = function(c: any)
						paint(c, Learn.demo(id, frame:get()), fit().demo_k)
					end,
				},
			},
			ui.row {
				gap = "$space.1",
				items = "center",
				flex_wrap = true,
				D.Button(tracked(hub, {
					id = "learn-play",
					tone = "ghost",
					size = "sm",
					label = "Play or pause demo",
					on_click = toggle,
					ui.presence(function(): string
						return if playing:get() then "pause" else "play"
					end, function(which: string): Node
						return ui.row { gap = "$space.1", items = "center", icon(which), ui.text { if which == "pause" then "Pause demo" else "Play demo" } }
					end),
				})),
				D.Button(tracked(hub, { id = "learn-replay-demo", tone = "ghost", size = "sm", label = "Replay demo", on_click = replay_demo, icon("replay"), ui.text { "Replay demo" } })),
			},
		}

		local nav = ui.presence(function(): string
			rev:get()
			return if Learn.last(s) then "last" elseif s.step == 1 then "first" else "mid"
		end, function(which: string): Node
			local row: any = { w_full = true, gap = "$space.2", items = "center", flex_wrap = true }
			if which ~= "first" then
				table.insert(row, D.Button(tracked(hub, { id = "learn-prev", tone = "ghost", size = "sm", label = "Previous step", on_click = ctl.prev, icon("back"), ui.text { "Previous" } })))
			end
			table.insert(row, ui.div { grow = 1 })
			if which == "last" then
				table.insert(row, D.Button(tracked(hub, { id = "learn-replay-lesson", tone = "secondary", size = "sm", label = "Replay lesson", on_click = replay_lesson, icon("replay"), ui.text { "Replay lesson" } })))
				table.insert(row, D.Button(tracked(hub, { id = "learn-finish", tone = "primary", size = "sm", label = "All lessons", on_click = back, ui.text { "All lessons" } })))
			else
				table.insert(row, D.Button(tracked(hub, { id = "learn-next", tone = "primary", size = "sm", label = "Next step", on_click = ctl.next, ui.text { "Next" }, icon("next") })))
			end
			return ui.row(row)
		end, { w_full = true })

		return ui.column {
			id = "learn-lesson",
			w_full = true,
			gap = "$space.4",
			ui.row {
				w_full = true,
				gap = "$space.2",
				items = "center",
				flex_wrap = true,
				D.Button(tracked(hub, {
					id = "learn-back",
					tone = "ghost",
					size = "sm",
					label = "Back to lessons",
					on_click = back,
					-- (the row that opened this lesson is gone: focus comes here)
					on_mount = function(el: any)
						if hub.entering then
							hub.entering = false
							hub.focus_later(el)
						end
					end,
					icon("back"),
					ui.text { "Lessons" },
				})),
				caption(Learn.category_label(s.lesson.category)),
				ui.div { grow = 1 },
				D.Steps { count = #s.lesson.steps, current = function(): number
					rev:get()
					return s.step
				end },
				caption(function(): string
					rev:get()
					return `Step {s.step} of {#s.lesson.steps}`
				end),
			},
			ui.column {
				w_full = true,
				gap = "$space.1",
				D.Text { s.lesson.title, style = "caption", tone = "secondary" },
				D.Text { function(): string
					return step().title
				end, style = "heading" },
				D.Text { function(): string
					return step().body
				end, style = "body", tone = "secondary" },
			},
			ui.row {
				w_full = true,
				gap = "$space.4",
				items = "start",
				flex_wrap = true, -- (the demo goes under the sample when they do not fit side by side)
				ui.column { gap = "$space.2", min_w = 0, grow = 1, caption("Try it on this sample. Your designs stay as they are."), stage, actions, history },
				demo,
			},
			nav,
			ui.row {
				gap = "$space.3",
				items = "center",
				flex_wrap = true,
				ui.row { gap = "$space.1", items = "center", D.Kbd { keys = "Esc", tone = "quiet" }, caption("Lessons") },
				ui.row { gap = "$space.1", items = "center", D.Kbd { keys = "PageUp", tone = "quiet" }, D.Kbd { keys = "PageDown", tone = "quiet" }, caption("Steps") },
				ui.row { gap = "$space.1", items = "center", D.Kbd { keys = "K", tone = "quiet" }, caption("Play or pause") },
				ui.row { gap = "$space.1", items = "center", D.Kbd { keys = "Home", tone = "quiet" }, caption("Replay") },
			},
		}
	end

	-- ── the list ────────────────────────────────────────────────────────

	local function lesson_row(l: any, i: number, hub: any): Node
		return ui.button(tracked(hub, {
			id = `learn-lesson-{l.id}`,
			label = `{l.title}. {l.summary}`,
			w_full = true,
			px = "$space.3",
			py = "$space.2",
			gap = "$space.3",
			items = "center",
			rounded = "$radius.md",
			border = 1,
			border_color = "$border.subtle",
			bg = "#00000000",
			hover = { bg = "$zeron.secondary.bg" },
			on_click = function()
				hub.open(l.id)
			end,
			on_focus = function()
				hub.at = i
			end,
			on_mount = function(el: any)
				hub.rows[i] = el
				-- back from this row's lesson: focus returns to it; else the
				-- editor sheet starts on the first lesson
				if hub.return_to == l.id then
					hub.return_to = nil
					hub.at = i
					hub.focus_later(el)
				elseif i == 1 and hub.rows.autofocus then
					hub.rows.autofocus = false
					hub.at = 1
					hub.focus_later(el)
				end
			end,
			ui.div {
				w = 72,
				h = 42,
				shrink = 0,
				rounded = "$radius.sm",
				bg = "$zeron.secondary.bg",
				overflow = "hidden",
				ui.canvas {
					w = 72,
					h = 42,
					draw = function(c: any)
						paint(c, Learn.demo(l.id, Learn.frames()), 0.3)
					end,
				},
			},
			ui.column {
				grow = 1,
				min_w = 0,
				gap = 2,
				D.Text { l.title, style = "label" },
				D.Text { l.summary, style = "caption", tone = "secondary", truncate = true },
			},
			ui.column {
				shrink = 0,
				items = "end",
				gap = 2,
				D.Text { `{#l.steps} steps`, style = "caption", tone = "tertiary" },
				D.Text { `{l.minutes} min`, style = "caption", tone = "tertiary" },
			},
			ui.row { color = "$text.tertiary", icon("next", 14) },
		}))
	end

	-- The editor sheet's guard, for a key the hub did not use while focus is
	-- inside the sheet (its Close button included): true keeps it from the
	-- editor behind (the canvas's Delete, tool letters, Shift+Space preview,
	-- Ctrl+Enter play, Ctrl+C, Ctrl+Z, ?). Passed on: Tab and Shift+Tab
	-- (focus moves), Enter and Space while a button has focus (it presses),
	-- the editor's palette and Find (Ctrl+P, Ctrl+F), a field's own keys.
	function V.guarded(k: any, button_focused: (() -> boolean)?): boolean
		if k.editing then
			return false
		end
		local key = k.key or ""
		local mod = k.cmd or k.ctrl or k.alt
		if key == "Tab" and not mod then
			return false
		end
		if (key == "Enter" or key == " " or key == "Space") and not mod and not k.shift then
			return not (button_focused ~= nil and button_focused())
		end
		if (k.cmd or k.ctrl) and not k.alt and not k.shift and (key == "p" or key == "P" or key == "f" or key == "F") then
			return false
		end
		return true
	end

	function V.sheet_key(ctl: any, k: any, button_focused: (() -> boolean)?): boolean
		local key = k.key
		-- a held key's repeats: Enter, Space, Escape act once (not again, nor
		-- on the control that has just taken focus), and reach nothing behind
		if k["repeat"] and not k.editing and (key == "Enter" or key == " " or key == "Space" or key == "Escape") then
			return true
		end
		if ctl.hub_key and ctl.hub_key(k) then
			return true
		end
		-- Enter or Space on one of the sheet's own controls: pressed here,
		-- once (passed on, the editor behind would act on it instead)
		if (key == "Enter" or key == " " or key == "Space") and not (k.cmd or k.ctrl or k.alt or k.shift or k.editing) and ctl.btn then
			local press = ctl.btn.press
			if press then
				press()
			end
			return true
		end
		return V.guarded(k, button_focused)
	end

	-- The lesson categories: one tablist (a single Tab stop in the host),
	-- each pill chosen on focus as the DS tabs are, and saying when it has
	-- focus (ctl.tab) so the hub can move along them with the arrows.
	local function categories(how: string, category: any, count: { [string]: number }, ctl: any): Node
		ctl.tabs = {}
		local pills = {}
		for i, c in Learn.CATEGORIES do
			local function chosen(): boolean
				return category:get() == c.value
			end
			table.insert(pills, ui.row {
				id = `learn-cat-{c.value}`,
				role = "tab",
				selected = chosen,
				label = c.label,
				focusable = true,
				cursor = "pointer",
				h = 26,
				px = "$space.3",
				gap = "$zeron.space.tight",
				items = "center",
				shrink = 0,
				rounded = "$radius.lg",
				bg = function(): string
					return if chosen() then "$zeron.selected.flat.bg" else "#00000000"
				end,
				color = function(): string
					return if chosen() then "$text.primary" else "$text.secondary"
				end,
				hover = { color = "$text.primary" },
				focus = D.control.ring,
				on_click = function()
					ctl.choose(i)
				end,
				on_focus = function()
					ctl.tab = i
					ctl.btn = nil
					ctl.at = nil -- (Down from here: the first lesson)
					ctl.choose(i)
				end,
				on_blur = function()
					if ctl.tab == i then
						ctl.tab = nil
					end
				end,
				on_mount = function(el: any)
					ctl.tabs[i] = el
				end,
				ui.text { if how == "compact" then Learn.SHORT[c.value] else c.label, literal = true, text_size = "$font.size.sm", weight = "$font.weight.medium" },
				ui.text { tostring(count[c.value] or 0), tabular = true, text_size = "$font.size.xs", color = "$text.tertiary" },
			})
		end
		return ui.row {
			id = "learn-categories",
			role = "tablist",
			label = "Lesson categories",
			gap = "$zeron.space.hair",
			items = "center",
			flex_wrap = true,
			table.unpack(pills),
		}
	end

	-- props: { host: "gallery" | "editor", ctl: table? (the hub's callbacks
	-- for its host and tests), on_close: (() -> ())?, autofocus: boolean?,
	-- inner: (() -> number)? (the width the hub has; default 640) }
	local function hub(props: any): Node
		local category = ui.use_state("all")
		local screen = ui.use_state("list")
		local ctl: any = props.ctl or {}
		ctl.rows = {}
		V.last = ctl
		local alive = true
		ui.on_cleanup(function()
			alive = false -- (a focus asked for just before the sheet closed stays undone)
		end)
		function ctl.focus_later(el: any)
			ui.after(0, function()
				if alive and el and el.focus then
					el:focus()
				end
			end)
		end
		local function fit(): any
			return Learn.fit(if props.inner then props.inner() else 640)
		end
		ctl.fit = fit
		function ctl.open(id: string)
			ctl.entering = true
			ctl.btn = nil -- (its row is going)
			screen:set(id)
		end
		local function back()
			ctl.btn = nil
			local was = screen:peek()
			if was ~= "list" then
				ctl.return_to = was
			end
			screen:set("list")
		end
		ctl.back, ctl.category, ctl.screen = back, category, screen
		ctl.tab, ctl.tabs = nil, {}
		function ctl.choose(i: number)
			local c = Learn.CATEGORIES[i]
			if c and category:peek() ~= c.value then
				category:set(c.value)
				ctl.at = nil
			end
		end
		function ctl.move_tab(i: number)
			ctl.tab = i
			ctl.btn = nil
			ctl.at = nil
			ctl.choose(i)
			local el = ctl.tabs[i]
			if el and el.focus then
				el:focus()
			end
		end
		local function focus_row(i: number)
			local el = ctl.rows[i]
			if el and el.focus then
				el:focus()
			end
			ctl.at = i
			ctl.tab = nil
		end
		ctl.hub_key = function(k: any): boolean
			if k.editing then
				return false
			end
			if k.key == "Escape" and k["repeat"] then
				return true -- (a held Escape goes back or closes once)
			end
			if screen:peek() ~= "list" then
				if k.key == "Escape" and not k.cmd and not k.alt then
					back()
					return true
				end
				return ctl.lesson ~= nil and ctl.lesson.key ~= nil and ctl.lesson.key(k)
			end
			if k.cmd or k.ctrl or k.alt then
				return false
			end
			local list = Learn.filter(category:peek())
			-- on a category pill: Left, Right, Home, End move along them here
			-- (a true answer stops the host's own tablist keys, and passed on
			-- they would reach the editor behind and nudge its selection)
			local t = ctl.tab
			if t and not k.shift then
				local last = #Learn.CATEGORIES
				local to = if k.key == "ArrowRight" then (t % last) + 1
					elseif k.key == "ArrowLeft" then ((t - 2) % last) + 1
					elseif k.key == "Home" then 1
					elseif k.key == "End" then last
					else nil
				if to then
					ctl.move_tab(to)
					return true
				end
			end
			if k.key == "ArrowDown" or k.key == "ArrowUp" then
				local at = ctl.at or 0
				at = if k.key == "ArrowDown" then math.min(#list, at + 1) else math.max(1, at - 1)
				focus_row(at)
				return true
			elseif k.key == "Escape" and props.on_close then
				props.on_close()
				return true
			end
			return false
		end
		local count = {}
		for _, c in Learn.CATEGORIES do
			count[c.value] = #Learn.filter(c.value)
		end
		return ui.column {
			id = if props.host == "editor" then "learn-hub-editor" else "learn-hub",
			label = "Learn Design Lab",
			w_full = true,
			gap = "$space.4",
			-- (in the editor the sheet takes the keys, around its Close too)
			on_key = if props.host == "editor" then nil else ctl.hub_key,
			ui.presence(function(): string
				return screen:get()
			end, function(which: string): Node
				if which ~= "list" then
					local here = {}
					ctl.lesson = here
					return ui.component(function(): Node
						return lesson_view(which, back, here, fit, ctl)
					end)({})
				end
				ctl.lesson = nil
				return ui.column {
					id = "learn-list",
					w_full = true,
					gap = "$space.4",
					ui.column {
						w_full = true,
						gap = "$space.1",
						D.Text { "Learn Design Lab", style = "title" },
						D.Text { "Short lessons, from your first frame to reusable components.", style = "body", tone = "secondary" },
					},
					ui.presence(function(): string
						return if fit().compact then "compact" else "wide"
					end, function(how: string): Node
						return categories(how, category, count, ctl)
					end, { w_full = true }),
					ui.presence(function(): string
						return category:get()
					end, function(_: string): Node
						local list = Learn.filter(category:peek())
						ctl.rows = { autofocus = props.autofocus == true and not ctl.started }
						ctl.started = true
						if #list == 0 then
							return D.Text { "No lessons in this category yet.", style = "body", tone = "tertiary" }
						end
						local col: any = { id = "learn-lessons", w_full = true, gap = "$space.2", role = "list" }
						for i, l in list do
							table.insert(col, lesson_row(l, i, ctl))
						end
						return ui.column(col)
					end, { w_full = true }),
				}
			end, { w_full = true }),
		}
	end

	function V.hub(props: any): Node
		return ui.component(hub)(props)
	end

	-- The editor's sheet, one per mounted editor: Command palette, Help,
	-- Learn Design Lab opens it (through the handle attached to `editor`, the
	-- shell's ext_ctx). Sized to the editor (`area()`: its w and h), the
	-- body scrolling. props: { editor, L, area, focus (back to the canvas),
	-- button_focused, ctl? }.
	function V.sheet(props: any): Node
		local open = ui.use_state(false)
		local L = props.L or {}
		local ctl: any = props.ctl or {}
		local function lay(): any
			local a = if props.area then props.area() else nil
			return Learn.layout(if a then a.w else 1024, if a then a.h else 768)
		end
		ctl.layout = lay
		local function close()
			if not open:peek() then
				return
			end
			ctl.btn = nil
			open:set(false)
			if props.focus then
				props.focus()
			end
		end
		local handle = {
			is_open = function(): boolean
				return open:peek() == true
			end,
			open = function()
				open:set(true)
			end,
			close = close,
		}
		ctl.sheet = handle
		ui.on_cleanup(Learn.attach(props.editor, handle))
		return ui.presence(function(): string
			return if open:get() then "open" else "closed"
		end, function(which: string): Node
			if which ~= "open" then
				return ui.div { id = "learn-sheet-closed", w = 0, h = 0 }
			end
			return ui.column {
				id = "learn-sheet",
				role = "dialog",
				label = "Learn Design Lab",
				absolute = true,
				left = function(): number
					return lay().left
				end,
				top = function(): number
					return lay().top
				end,
				w = function(): number
					return lay().sheet_w
				end,
				max_h = function(): number
					return lay().max_h
				end,
				rounded = 14,
				bg = L.panel_solid,
				border = 1,
				border_color = L.border,
				shadow = L.pop_shadow,
				overflow = "hidden",
				on_key = function(k: any): boolean
					return V.sheet_key(ctl, k, props.button_focused)
				end,
				ui.row {
					w_full = true,
					pt = 12,
					pr = 12,
					pl = function(): number
						return lay().pad
					end,
					items = "center",
					gap = "$space.2",
					shrink = 0,
					ui.row { color = "$text.secondary", icon("learn", 16) },
					D.Text { "Learn", style = "label" },
					ui.div { grow = 1 },
					D.Button(tracked(ctl, { id = "learn-close", tone = "ghost", size = "sm", icon = true, label = "Close Learn", on_click = close, icon("close", 14) })),
				},
				ui.scroll {
					w_full = true,
					min_h = 0,
					grow = 1,
					fade = { 12, 12 },
					fade_overflow = true,
					ui.column {
						w_full = true,
						px = function(): number
							return lay().pad
						end,
						pt = 8,
						pb = 20,
						V.hub {
							host = "editor",
							ctl = ctl,
							on_close = close,
							autofocus = true,
							inner = function(): number
								return lay().inner
							end,
						},
					},
				},
			}
		end)
	end

	return V
end
