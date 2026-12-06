local ds = require("@ds")
local motion = require("@ds/motion")
local locale = require("@ds/locale")
local route = require("@app/screens/shell/route")
local shell_view = require("@app/screens/shell/view")
local fit = require("@app/screens/shell/fit")
local sessions = require("@account/sessions")
local appearance = require("@app/screens/shell/appearance")
local art = require("@app/screens/shell/art")
local boundary = require("@app/screens/shell/boundary")
-- Which of Zeron's built-in plugins run (Orchestrators' hooks here).
local plugins = require("@account/plugins")

export type Props = {
	files: State<boolean>,
	width: () -> number,
}

-- The title bar's height (Zeron's): the pages start under it, the
-- wallpaper runs under it to the window's top.
local TITLE_H = require("@app/screens/chat/dock").TITLE_H
-- The title line's own room: under the bar's 4 of top padding, its
-- controls centred 21 down; and what its right end keeps for them.
local TITLE_TOP, TITLE_RIGHT = 4, 64
local FILES_MIN, FILES_W = fit.RIGHT_PANE_MIN, 660

return function(props: Props): Node
	local box = ui.ref()
	local px = ui.state("shell_wallpaper_px", 0.5)
	local py = ui.state("shell_wallpaper_py", 0.5)
	local function home(): boolean
		return route.chat:get().name == "home"
	end
	local function in_session(): boolean
		return route.chat:get().name == "session"
	end
	local function on_plugin(): boolean
		return route.own_page(route.current:get().name)
	end

	local view = ui.presence(function(): string
		if route.own_page(route.chat:get().name) then
			return "none"
		end
		return if in_session() then "session" else "home"
	end, function(kind: string): Node
		if kind == "none" then
			return ui.div {}
		end
		if kind == "session" then
			return boundary.screen(boundary.named("shell.boundary.screen.session_page"), "@app/screens/chat", function(chat): Node
				return chat.Session()
			end)
		end
		return boundary.screen(boundary.named("shell.boundary.screen.new_chat_page"), "@app/screens/chat", function(chat): Node
			return chat.Home()
		end)
	end, { w_full = true, h_full = true })

	local pane: ContainerProps = ds.wallpaper.follow(box, px, py, function(): boolean
		return home() and string.find(appearance.showing:peek(), "^plugin:") ~= nil
	end)
	pane.ref = box
	pane.id = "shell-page"
	pane.hook = "shell.page"
	pane.grow = 1
	pane.min_w = 0
	pane.h_full = true
	pane.relative = true
	pane.overflow = "hidden"
	ui.effect(function()
		local on = home() and not on_plugin() and appearance.showing:get() ~= "none"
		if art.showing:peek() ~= on then
			art.showing:set(on)
		end
	end)
	table.insert(
		pane,
		ds.Wallpaper {
			effect = appearance.effect_now,
			shown = function(): boolean
				return home() and not on_plugin()
			end,
			width = props.width,
			picture = function(): any
				return if appearance.showing:peek() == "image" then appearance.image:peek() else nil
			end,
			key = function(): string
				local showing = appearance.showing:get()
				if showing == "image" then
					local image = appearance.image:get()
					return if image then `image:{image.x}:{image.y}:{image.zoom}:{image.path}` else ""
				end
				return if showing == "none" then "" else showing
			end,
			content = function(key: string): Node
				local image = appearance.image:peek()
				if string.find(key, "^image:") and image then
					return ds.wallpaper.Picture { src = image.path, w = image.w, h = image.h, x = image.x, y = image.y, zoom = image.zoom }
				end
				return ui.div { id = "new-chat-background", absolute = true, left = 0, right = 0, top = 0, bottom = 0 }
			end,
			provide = {
				pointer = ui.computed(function(): { x: number, y: number }
					return { x = px:get(), y = py:get() }
				end),
			},
		}
	)
	table.insert(pane, ui.column {
		absolute = true,
		left = 0,
		right = 0,
		top = TITLE_H,
		bottom = 0,
		opacity = function(): number
			return if on_plugin() then 0 else 1
		end,
		view,
	})
	local chat_screen = boundary.load("@app/screens/chat")
	if chat_screen and chat_screen.Composer then
		table.insert(pane, boundary.screen(boundary.named("shell.boundary.screen.composer"), "@app/screens/chat", function(c): Node
			return c.Composer { panel_on_home = false }
		end, { pass = true }))
	end
	table.insert(pane, ui.div {})
	local open_chat = ui.computed(function(): sessions.Chat?
		local s = route.session:get()
		-- (A crew thread or side chat opened as its own chat too.)
		return if s then route.find_chat(s.id) else nil
	end)
	local has_chat = ui.computed(function(): boolean
		return open_chat:get() ~= nil
	end)
	local chat_title = ui.computed(function(): string
		local c = open_chat:get()
		return if c then c.title else ""
	end)
	local chat_agent = ui.computed(function(): string
		local c = open_chat:get()
		return if c and c.agent then c.agent else ""
	end)
	local inset = (ui.theme.get("space.4") :: number?) or 16
	local after_controls = (ui.theme.get("space.1") :: number?) or 4
	local function title_left(full: boolean?, tracked: boolean?): number
		if shell_view.collapsed:get() or not fit.current:get().sidebar then
			return ds.TitleBar.controls_end(full, tracked) + after_controls
		end
		return inset
	end
	local function full_screen_shift(full: boolean?, tracked: boolean?): number
		return title_left(full, tracked) - title_left(false, tracked)
	end
	local header_ref = ui.ref()
	ds.TitleBar.follow(header_ref, {
		x = function(full: boolean): number
			return full_screen_shift(full)
		end,
	}, motion.sidebar)
	table.insert(
		pane,
		ui.show(
			function(): boolean
				return has_chat:get() and not on_plugin()
			end,
			ui.row {
				id = "session-header",
				provide = {
					session = ui.computed(function(): string?
						local s = route.session:get()
						return if s then s.id else nil
					end),
				},
				absolute = true,
				top = function(): number
					return ds.TitleBar.middle() - (TITLE_H - TITLE_TOP) / 2
				end,
				h = TITLE_H - TITLE_TOP,
				ref = header_ref,
				left = motion.tween(ui.computed(function(): number
					return title_left(false, true)
				end), motion.sidebar),
				x = full_screen_shift(ds.TitleBar.full_screen_now(), false),
				right = function(): number
					return ui.raw(TITLE_RIGHT - 10 + ds.TitleBar.actions_right(), "the title bar's controls at the right, and their room")
				end,
				gap = "$zeron.space.tight",
				items = "center",
				pointer_events = "none",
				ui.row {
					id = "page-title",
					grow = 1,
					min_w = 0,
					h_full = true,
					gap = "$zeron.space.tight",
					items = "center",
					ui.presence(function(): string
						return chat_agent:get()
					end, function(mark: string): Node
						if mark == "" then
							return ui.div {}
						end
						return ui.div { shrink = 0, ds.Mark { name = mark :: any, size = 14, bare = true } }
					end),
					ds.FadeText {
						function(): string
							return chat_title:get()
						end,
						grow = 1,
						min_w = 0,
						text_size = "$font.size.sm",
						weight = "$font.weight.medium",
						color = "$zeron.title",
					},
				},
				-- How a working session's work is going, a line in its head
				-- (Orchestrators', while it's on).
				ui.show(function(): boolean
					return plugins.on("orchestrators")
				end, function(): Node
					local orch = plugins.module("orchestrators")
					return orch.progress.Header(function(): string?
						local s = route.session:get()
						return if s then s.id else nil
					end)
				end),
			}
		)
	)
	local function plugin_page(key: string): Node
		local plugin, page = string.match(key, "^([^/]*)/(.*)$")
		local listed: any = nil
		for _, p in (ui.shared("plugins.pages", {} :: { any }):peek() or {}) :: { any } do
			if p.plugin == plugin and p.id == page then
				listed = p
			end
		end
		local title = if listed then listed.title else "Plugin"
		return ui.column {
			w_full = true,
			h_full = true,
			provide = { page = { id = page, title = title }, panel = { page = { plugin = plugin, id = page } } },
			ui.column {
				class = `plugin-page plugin-{plugin}`,
				w_full = true,
				h_full = true,
				ds.EmptyState {
					icon = "widget",
					size = "sm",
					fill = true,
					title = if listed then title else function(): string
						return locale.s("shell.page.plugin")
					end,
					body = ui.t("shell.page.plugin_off") :: any,
				},
			},
		}
	end
	table.insert(
		pane,
		ui.show(
			function(): boolean
				return route.current:get().name == "plugin"
			end,
			ui.column {
				id = "plugin-page-area",
				absolute = true,
				left = 0,
				right = 0,
				top = TITLE_H,
				bottom = 0,
				ui.presence(function(): string
					local c = route.current:get()
					return `{c.plugin or ""}/{c.page or ""}`
				end, plugin_page, { w_full = true, h_full = true }),
			}
		)
	)

	local function orchestration_page(kind: string): Node
		if kind == "control" then
			return boundary.screen(boundary.named("shell.boundary.screen.control"), "@app/builtin/orchestrators", function(orch): Node
				return orch.control_page.Page()
			end)
		end
		return boundary.screen(boundary.named("shell.boundary.screen.orchestrator"), "@app/builtin/orchestrators", function(orch): Node
			return orch.orchestrator_page.Page {
				id = function(): string?
					return route.current:get().orchestrator
				end,
			}
		end)
	end
	table.insert(
		pane,
		ui.show(
			function(): boolean
				local name = route.current:get().name
				return name == "control" or name == "orchestrator"
			end,
			ui.column {
				id = "orchestration-page-area",
				absolute = true,
				left = 0,
				right = 0,
				top = TITLE_H,
				bottom = 0,
				ui.presence(function(): string
					local name = route.current:get().name
					return if name == "orchestrator" then "orchestrator" else "control"
				end, orchestration_page, { w_full = true, h_full = true }),
			}
		)
	)

	table.insert(pane, ui.div { id = "page-drag", absolute = true, left = 0, right = 0, top = 0, h = TITLE_H, window_drag = true })

	local TREE = fit.TREE
	local files_w = ui.persist("shell_files_width", FILES_W)
	local chosen = ui.persist("shell_panel_width_chosen", false)
	local from_x, from_w, resizing = 0, 0, false
	local drag_held = ui.use_state(nil :: { w: number, docked: boolean }?)
	local edge_over = ui.use_state(false)
	local shown = ui.computed(function(): boolean
		return props.files:get() and (in_session() or on_plugin()) and fit.current:get().right
	end)
	local function sidebar_settled(): number
		local f = fit.current:get()
		return if f.sidebar and not shell_view.collapsed:get() then f.sidebar_limit else 0
	end
	local function tree_part(): number
		return if fit.current:get().files then TREE else 0
	end
	local row_ref = ui.ref()
	local function expanded(): boolean
		return shown:get() and shell_view.expanded:get()
	end
	ui.effect(function()
		if (not shown:get() or expanded()) and (resizing or drag_held:peek() ~= nil) then
			resizing = false
			drag_held:set(nil)
		end
	end)
	local function reserve(): number
		return if on_plugin() then 0 else TREE
	end
	local right_w = ui.state("shell_panel_right_now", math.max(files_w:peek() - reserve(), 0))
	local function right_pref(): number
		return math.max(files_w:get() - reserve(), 0)
	end
	local alloc = { vw = fit.viewport:peek(), side = sidebar_settled(), tree = tree_part(), pref = right_pref() }
	ui.effect(function()
		local vw, side, tree, pref = fit.viewport:get(), sidebar_settled(), tree_part(), right_pref()
		local was = alloc
		alloc = { vw = vw, side = side, tree = tree, pref = pref }
		if vw <= 0 or not shown:get() then
			return
		end
		local allowed = vw - side - tree - fit.CHAT_PANEL_MIN
		local r = right_w:peek()
		if pref ~= was.pref then
			r = math.min(pref, allowed)
		elseif r > allowed then
			r = allowed
		elseif vw > was.vw and r < pref then
			local was_allowed = was.vw - was.side - was.tree - fit.CHAT_PANEL_MIN
			if r >= was_allowed - 0.5 then
				r = math.min(pref, allowed)
			end
		elseif side < was.side and r < pref then
			r = math.min(pref, allowed)
		end
		r = math.max(r, math.min(fit.RIGHT_PANE_MIN - tree, allowed))
		r = math.max(r, 0)
		if r ~= right_w:peek() then
			right_w:set(r)
		end
	end)
	local VIEW = (ui.theme.get("zeron.files.view") :: number?) or fit.RIGHT_PANE_MIN
	local AGAIN = 24
	local floated_narrow = false
	local tree_docked = ui.computed(function(): boolean
		local held = drag_held:get()
		if held then
			return held.docked
		end
		if not fit.current:get().files then
			floated_narrow = false
			return false
		end
		local least = if floated_narrow then VIEW + AGAIN else VIEW
		local docked = right_w:get() >= least - 0.5
		floated_narrow = not docked
		return docked
	end)
	local held_rest: number? = nil
	local rest_w = ui.computed(function(): number
		if shown:get() then
			local r = tree_part() + right_w:get()
			held_rest = r
			return r
		end
		return held_rest or files_w:get()
	end)
	local function target(): number
		if expanded() then
			local room: number = row_ref.width or 0
			if room > 0 then
				return room
			end
		end
		return if shown:get() then rest_w:get() else 0
	end
	local open_w = ui.state("shell_files_shown_width", target())
	local revealing = ui.use_state(false)
	local base = open_w:peek()
	local off = ui.use_state(0)
	-- (The page lands as the step ends: ds/motion `landing`.)
	motion.glide("panel", off)
	local easing: any = nil
	local steps = 0
	local function owner(peek: boolean): string
		local c: any = if peek then route.chat:peek() else route.chat:get()
		if c.name == "plugin" then
			return `page:{c.plugin or ""}/{c.page or ""}`
		end
		return if c.name == "session" then `chat:{c.session or ""}` else c.name or ""
	end
	local function now_of(): { [string]: any }
		local f = fit.current:peek()
		return {
			vw = fit.viewport:peek(),
			shown = shown:peek(),
			expanded = expanded(),
			sidebar = f.sidebar and not shell_view.collapsed:peek(),
			files = f.files,
			owner = owner(true),
		}
	end
	local seen: { [string]: any } = now_of()
	ui.effect(function()
		local f = fit.current:get()
		local now: { [string]: any } = {
			vw = fit.viewport:get(),
			shown = shown:get(),
			expanded = expanded(),
			sidebar = f.sidebar and not shell_view.collapsed:get(),
			files = f.files,
			owner = owner(false),
		}
		local to = target()
		local opened = now.shown ~= seen.shown or now.expanded ~= seen.expanded
		local flipped = opened or now.sidebar ~= seen.sidebar or now.files ~= seen.files
		local resized = now.vw ~= seen.vw
		local moved = now.owner ~= seen.owner
		seen = now
		if to == base and not moved then
			return
		end
		if moved then
			if easing then
				easing:cancel()
				easing = nil
			end
			revealing:set(false)
			off:set(0)
			base = to
		elseif resizing then
			if easing then
				easing:cancel()
				easing = nil
			end
			off:set(0)
			base = to
		elseif flipped or not (resized or (now.expanded and not opened)) then
			local showing = base + off:peek()
			base = to
			if easing then
				easing:cancel()
				easing = nil
			end
			if opened then
				revealing:set(true)
			end
			off:set(showing - to)
			local params = motion.column(off:peek(), 0)
			steps += 1
			local this = steps
			params.onComplete = function()
				if steps == this then
					easing = nil
					revealing:set(false)
				end
			end
			easing = anime.animate(off, params)
		else
			base = to
		end
		open_w:set(base + off:peek())
	end)
	ui.effect(function()
		local o = off:get()
		local w = base + o
		if open_w:peek() ~= w then
			open_w:set(w)
		end
	end)
	local split = { on = shown:peek() }
	ui.effect(function()
		local on = shown:get()
		local changed = on ~= split.on
		split = { on = on }
		local vw = fit.viewport:peek()
		if changed and on and not shell_view.expanded:peek() and vw > 0 then
			local side = sidebar_settled()
			if not chosen:peek() then
				local keep = reserve()
				files_w:set(keep + fit.content_split(math.max(vw - side - keep, 0)))
			else
				local allowed = vw - side - tree_part() - fit.CHAT_PANEL_MIN
				local r = math.max(math.min(math.max(right_pref(), fit.RIGHT_PANE_MIN - tree_part()), allowed), 0)
				if r ~= right_w:peek() then
					right_w:set(r)
				end
			end
		end
	end)
	local function inner_w(): number
		if revealing:get() then
			return math.max(rest_w:get(), open_w:get())
		end
		return open_w:get()
	end
	local function set_width(want: number)
		local tree = if fit.current:peek().files then TREE else 0
		local most = math.max(FILES_MIN, fit.viewport:peek() - sidebar_settled() - fit.CHAT_PANEL_MIN)
		local w = math.clamp(want, FILES_MIN, most)
		files_w:set(reserve() + w - tree)
		if not chosen:peek() then
			chosen:set(true)
		end
	end
	local beside = ui.column {
		id = "shell-files",
		hook = "shell.files",
		w = open_w,
		h_full = true,
		shrink = 0,
		overflow = "hidden",
		relative = true,
		ui.column {
			w = inner_w,
			h_full = true,
			if boundary.load("@app/screens/panel")
				then boundary.screen(boundary.named("shell.boundary.screen.panel"), "@app/screens/panel", function(panel): Node
					return panel.Panel {
						visible = function(): boolean
							return shown:get()
						end,
						project = route.project,
						session = route.session,
						page = route.page,
						left = function(): number
							return props.width() - open_w:get()
						end,
						hold = function(): number
							return math.min(0, open_w:get() - inner_w())
						end,
						docked = function(): boolean
							return tree_docked:get()
						end,
					}
				end)
				else boundary.screen(boundary.named("shell.boundary.screen.files"), "@app/screens/files", function(files): Node
					return files.Pane { project = route.project, session = route.session }
				end),
		},
		ui.div { absolute = true, left = 0, top = 0, bottom = 0, w = 1, bg = function(): string
			if expanded() then
				return "#00000000"
			end
			return if edge_over:get() or drag_held:get() ~= nil then "$border.strong" else "$border.subtle"
		end, pointer_events = "none" },
		ui.div {
			absolute = true,
			left = 0,
			top = 0,
			bottom = 0,
			w = function(): number
				return if expanded() then 0 else 6
			end,
			cursor = "col_resize",
			label = ui.t("shell.page.resize_files"),
			on_hover = function(inside: boolean)
				edge_over:set(inside)
			end,
			role = "slider",
			min = FILES_MIN,
			max = 8192,
			step = 16,
			value = function(): number
				return open_w:get()
			end,
			value_text = function(): string
				return `{math.floor(open_w:get())} points wide`
			end,
			on_change = function(v: number)
				set_width(v)
			end,
			focusable = true,
			hidden = function(): boolean
				return not shown:get() or expanded()
			end,
			focus = { outline = 0, bg = "$border.strong" },
			on_key = function(e): boolean
				if e.key ~= "ArrowLeft" and e.key ~= "ArrowRight" then
					return false
				end
				local by = (if e.shift then 64 else 16) * (if e.key == "ArrowLeft" then 1 else -1)
				set_width(open_w:peek() + by)
				return true
			end,
			on_press = function(e)
				from_x, from_w, resizing = e.x, open_w:peek(), true
				drag_held:set({ w = inner_w(), docked = tree_docked:peek() })
			end,
			on_pointer_move = function(e)
				if resizing then
					set_width(from_w - (e.x - from_x))
				end
			end,
			on_release = function()
				resizing = false
				drag_held:set(nil)
			end,
		},
	}
	return ui.row {
		ref = row_ref,
		grow = 1,
		min_w = 0,
		h_full = true,
		ui.column(pane),
		beside,
	}
end
