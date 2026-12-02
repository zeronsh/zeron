-- Settings → MCP → Computer use: opt-in macOS cua-driver toggle, live agent
-- cursor preview, and runtime driver preferences.

local ds = require("@ds")
local host = require("@app/screens/settings/host")
local cursor = require("@app/screens/settings/cursor_preview")

local M = {}

local supported = ui.state("settings_cu_supported", false)
local enabled = ui.state("settings_cu_enabled", false)
local theme = ui.state("settings_cu_theme", "default")
local overlay = ui.state("settings_cu_overlay", true)
local motion = ui.state("settings_cu_motion", "signature_arc")
local timing = ui.state("settings_cu_timing", "snappy")
local badges = ui.state("settings_cu_badges", "minimal")
local halo = ui.state("settings_cu_halo", true)
local float = ui.state("settings_cu_float", true)
local rotate = ui.state("settings_cu_rotate", "heading")
local max_dim = ui.state("settings_cu_max_dim", "auto")
local fast_path = ui.state("settings_cu_fast_path", "off")
local browser = ui.state("settings_cu_browser", false)
local problem = ui.state("settings_cu_problem", false)

local function took(answer: any)
	if type(answer) ~= "table" then
		return
	end
	supported:set(answer.supported == true)
	enabled:set(answer.enabled == true)
	if type(answer.theme) == "string" then theme:set(answer.theme) end
	overlay:set(answer.overlay ~= false)
	if type(answer.motion_style) == "string" then motion:set(answer.motion_style) end
	if type(answer.timing) == "string" then timing:set(answer.timing) end
	if type(answer.badges) == "string" then badges:set(answer.badges) end
	halo:set(answer.halo ~= false)
	float:set(answer.float ~= false)
	if type(answer.rotate) == "string" then rotate:set(answer.rotate) end
	if type(answer.max_image_dimension) == "string" then max_dim:set(answer.max_image_dimension) end
	if type(answer.fast_path) == "string" then fast_path:set(answer.fast_path) end
	browser:set(answer.browser == true)
	problem:set(false)
end

local function failed()
	problem:set(true)
	host.call("computer.get"):after(took, function() end)
end

local function set(change: { [string]: any })
	host.call("computer.set", change):after(took, failed)
end

local function select_binding(state: any, key: string): any
	return {
		get = function(_) return state:get() end,
		peek = function(_) return state:peek() end,
		set = function(_, value: string)
			state:set(value)
			set { [key] = value }
		end,
	}
end

local theme_select = select_binding(theme, "theme")
local motion_select = select_binding(motion, "motion_style")
local timing_select = select_binding(timing, "timing")
local badges_select = select_binding(badges, "badges")
local rotate_select = select_binding(rotate, "rotate")
local max_dim_select = select_binding(max_dim, "max_image_dimension")
local fast_path_select = select_binding(fast_path, "fast_path")

function M.Section(): Node
	host.call("computer.get"):after(took, function() end)
	return ui.show(
		supported,
		ds.Settings.Section {
			title = "Computer use",
			description = function(): string
				return if problem:get()
					then "Couldn't save computer use settings. Check the data folder's permissions."
					else "Opt-in macOS desktop automation via cua-driver. Applies to new agent sessions."
			end,
			ds.Settings.Group {
				ds.Settings.Row {
					label = "Enable Computer use",
					description = "Expose computer_* tools so agents can inspect and control apps on this Mac in the background. Press Escape or Stop to interrupt.",
					control = ds.Switch {
						value = enabled,
						label = "Enable Computer use",
						on_change = function(on: boolean)
							set { enabled = on }
						end,
					},
				},
			},
			ui.show(
				enabled,
				ui.column {
					w_full = true,
					gap = "$space.3",
					ds.Settings.Group {
						ui.column {
							w_full = true,
							p = "$space.3",
							gap = "$space.3",
							cursor.Preview {
								theme = theme,
								overlay = overlay,
								motion = motion,
								timing = timing,
								badges = badges,
								rotate = rotate,
								halo = halo,
								float = float,
							},
							ui.row {
								w_full = true,
								gap = "$space.2",
								role = "radiogroup",
								label = "Cursor theme",
								cursor.ThemeCard { value = "sh.zeron.cursor.aurora", label = "Zeron Aurora", chosen = theme, on_pick = function(v: string) theme_select:set(v) end },
								cursor.ThemeCard { value = "default", label = "Stock Cua", chosen = theme, on_pick = function(v: string) theme_select:set(v) end },
							},
						},
						ds.Settings.Row {
							label = "Show agent cursor",
							description = "Draw the animated overlay cursor while an agent acts. Off starts the driver with --no-overlay.",
							control = ds.Switch {
								value = overlay,
								label = "Show agent cursor",
								on_change = function(on: boolean)
									set { overlay = on }
								end,
							},
						},
						ds.Settings.Row {
							label = "Cursor motion",
							description = "Path curve used as the agent cursor moves between targets.",
							control = ds.Select {
								value = motion_select,
								name = "Cursor motion",
								w = 170,
								options = {
									{ value = "signature_arc", label = "Signature arc" },
									{ value = "spring_settle", label = "Spring settle" },
									{ value = "magnetic", label = "Magnetic" },
									{ value = "comet_swoop", label = "Comet swoop" },
									{ value = "adaptive", label = "Adaptive" },
									{ value = "classic", label = "Classic" },
								},
							},
						},
						ds.Settings.Row {
							label = "Cursor speed",
							description = "How fast the cursor glides. Snappy uses a 100 ms glide; slower modes look calmer.",
							control = ds.Select {
								value = timing_select,
								name = "Cursor speed",
								w = 170,
								options = {
									{ value = "snappy", label = "Snappy (100 ms)" },
									{ value = "fitts", label = "Natural" },
									{ value = "relaxed", label = "Relaxed" },
									{ value = "steady", label = "Steady" },
									{ value = "calm", label = "Calm" },
								},
							},
						},
						ds.Settings.Row {
							label = "Cursor badges",
							description = "Session and action labels next to the agent cursor.",
							control = ds.Select {
								value = badges_select,
								name = "Cursor badges",
								w = 170,
								options = {
									{ value = "minimal", label = "Minimal" },
									{ value = "verbose", label = "Verbose" },
									{ value = "off", label = "Off" },
								},
							},
						},
						ds.Settings.Row {
							label = "Cursor rotation",
							description = "How the cursor tilts while gliding across the screen.",
							control = ds.Select {
								value = rotate_select,
								name = "Cursor rotation",
								w = 170,
								options = {
									{ value = "heading", label = "Heading" },
									{ value = "lean", label = "Lean" },
									{ value = "off", label = "Upright" },
								},
							},
						},
						ds.Settings.Row {
							label = "Cursor halo",
							description = "Soft glow ring behind the agent cursor.",
							control = ds.Switch {
								value = halo,
								label = "Cursor halo",
								on_change = function(on: boolean)
									set { halo = on }
								end,
							},
						},
						ds.Settings.Row {
							label = "Cursor float",
							description = "Subtle floating sway while the cursor is visible.",
							control = ds.Switch {
								value = float,
								label = "Cursor float",
								on_change = function(on: boolean)
									set { float = on }
								end,
							},
						},
					},
					ds.Settings.Group {
						ds.Settings.Row {
							label = "Screenshot max size",
							description = "Cap the screenshot long edge to save vision tokens, or keep native resolution.",
							control = ds.Select {
								value = max_dim_select,
								name = "Screenshot max size",
								w = 170,
								options = {
									{ value = "auto", label = "Driver default" },
									{ value = "1024", label = "1024 px" },
									{ value = "1440", label = "1440 px" },
									{ value = "1920", label = "1920 px" },
									{ value = "0", label = "Native" },
								},
							},
						},
						ds.Settings.Row {
							label = "Target guard",
							description = "Guard refuses clicks if the accessibility target shifted since the snapshot; Fast + Guard also returns compact action deltas.",
							control = ds.Select {
								value = fast_path_select,
								name = "Target guard",
								w = 170,
								options = {
									{ value = "off", label = "Off" },
									{ value = "guard", label = "Guard" },
									{ value = "on", label = "Fast + Guard" },
								},
							},
						},
						ds.Settings.Row {
							label = "Browser automation tools",
							description = "Expose typed computer_browser_* CDP tools (+11 tools in agent context).",
							control = ds.Switch {
								value = browser,
								label = "Browser automation tools",
								on_change = function(on: boolean)
									set { browser = on }
								end,
							},
						},
					},
				}
			),
		}
	)
end

return M
