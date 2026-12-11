package tasks

import "core:fmt"
import ui "libs:zgx"

Palette :: struct {
	base:                                  string,
	ink, canvas, surface, raised, overlay: string,
	ink_hover:                             string,
	accent, accent_hover, focus:           string,
	danger, success, warning:              string,
	pane_shadow:                           string,
	secondary, tertiary, quaternary:       f32,
	line_strong, line, line_subtle:        f32,
	wash, wash_strong, well, edge, halo:   f32,
	primary_off:                           f32,
}

METAL_DARK :: Palette {
	base         = "zgx-dark",
	ink          = "#f5f5f5",
	canvas       = "#0e0e0e",
	surface      = "#141414",
	raised       = "#181818",
	overlay      = "#1f1f1f",
	ink_hover    = "#dbdbdb",
	accent       = "#116dd2",
	accent_hover = "#1784fb",
	focus        = "#1884fc",
	danger       = "#fc2c3e",
	success      = "#14c370",
	warning      = "#f69412",
	pane_shadow  = "0 0 0 0 #00000000",
	secondary    = 0.66,
	tertiary     = 0.54,
	quaternary   = 0.38,
	line_strong  = 0.18,
	line         = 0.08,
	line_subtle  = 0.05,
	wash         = 0.06,
	wash_strong  = 0.08,
	well         = 0.08,
	edge         = 0.16,
	halo         = 0.3,
	primary_off  = 0.13,
}

METAL_LIGHT :: Palette {
	base         = "zgx-light",
	ink          = "#1c1c1c",
	canvas       = "#f5f5f5",
	surface      = "#fcfcfc",
	raised       = "#ffffff",
	overlay      = "#ffffff",
	ink_hover    = "#363636",
	accent       = "#1680f3",
	accent_hover = "#126fd4",
	focus        = "#1e86fc",
	danger       = "#fb2b3e",
	success      = "#14c16f",
	warning      = "#f59312",
	pane_shadow  = "0 1 3 0 #1c1c1c0f",
	secondary    = 0.68,
	tertiary     = 0.56,
	quaternary   = 0.40,
	line_strong  = 0.24,
	line         = 0.12,
	line_subtle  = 0.08,
	wash         = 0.0575,
	wash_strong  = 0.07,
	well         = 0.08,
	edge         = 0.10,
	halo         = 0.16,
	primary_off  = 0.15,
}

Token :: enum {
	Halo,
	Edge,
	Well,
	Primary,
	Primary_Hover,
	Primary_Ink,
	Primary_Off,
	Live,
	Idle,
}
tokens: [Token]ui.Token

Button :: enum {
	Primary,
	Icon,
}
button_style: ui.Recipe(Button)

Text :: enum {
	Title,
	Body,
	Caption,
}
text_style: ui.Recipe(Text)

metal: ui.Theme

EASE :: "cubicBezier(.16, 1, .3, 1)"
MOTION_FAST :: 100
MOTION :: 150
MOTION_ROW :: 200
ARRIVE_MS :: 16

BAR_HEIGHT :: 44
BAR_INSET :: 14
PANE_INSET :: 8
CONTROL_HEIGHT :: 32
ROW_HEIGHT :: 40
CHECK_SIZE :: 16
ICON_SIZE :: 24
RING :: 2
RING_GAP :: 1
SELECTED_GAP :: 2
RING_ROOM :: RING + SELECTED_GAP
METER_WIDTH :: 56

CHECK_MARK :: `<svg viewBox="0 0 16 16" xmlns="http://www.w3.org/2000/svg"><path d="M4 8.25 6.75 11 12 5.5" fill="none" stroke="#fff" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/></svg>`

bar_start, bar_end, bar_height: ui.Num

std :: proc(t: $E) -> ui.Token {
	return {u32(t)}
}

theme_of :: proc(p: Palette) -> ui.Theme {
	ink :: proc(share: f32) -> string {
		return fmt.tprintf("alpha({{text.primary}}, %v)", share)
	}
	set := [?]ui.Theme_Token {
		{std(ui.Color_Token.Background), p.canvas},
		{std(ui.Color_Token.Surface_Sunken), p.canvas},
		{std(ui.Color_Token.Surface_Base), p.surface},
		{std(ui.Color_Token.Surface_Raised), p.raised},
		{std(ui.Color_Token.Surface_Overlay), p.overlay},
		{std(ui.Color_Token.Text_Primary), p.ink},
		{std(ui.Color_Token.Text_Secondary), ink(p.secondary)},
		{std(ui.Color_Token.Text_Tertiary), ink(p.tertiary)},
		{std(ui.Color_Token.Text_Disabled), ink(p.quaternary)},
		{std(ui.Color_Token.Border_Strong), ink(p.line_strong)},
		{std(ui.Color_Token.Border), ink(p.line)},
		{std(ui.Color_Token.Border_Subtle), ink(p.line_subtle)},
		{std(ui.Color_Token.Accent), p.accent},
		{std(ui.Color_Token.Accent_Hover), p.accent_hover},
		{std(ui.Color_Token.Accent_Text), "#ffffff"},
		{std(ui.Color_Token.Focus_Ring), p.focus},
		{std(ui.Color_Token.Selection), fmt.tprintf("alpha(%s, 0.3)", p.focus)},
		{std(ui.Color_Token.Hover), ink(p.wash)},
		{std(ui.Color_Token.Pressed), ink(p.wash_strong)},
		{std(ui.Color_Token.Danger), p.danger},
		{std(ui.Color_Token.Success), p.success},
		{std(ui.Color_Token.Warning), p.warning},
		{std(ui.Color_Token.Info), p.focus},
		{std(ui.Color_Token.Input_Bg), "#00000000"},
		{std(ui.Radius.SM), "6"},
		{std(ui.Radius.MD), "8"},
		{std(ui.Radius.LG), "12"},
		{std(ui.Radius.XL), "16"},
		{std(ui.Font_Size.XS), "12"},
		{std(ui.Font_Size.SM), "13"},
		{std(ui.Font_Size.MD), "14"},
		{std(ui.Font_Size.LG), "16"},
		{std(ui.Font_Size.XL), "20"},
		{std(ui.Line_Height.XS), "16"},
		{std(ui.Line_Height.SM), "18"},
		{std(ui.Line_Height.MD), "20"},
		{std(ui.Line_Height.LG), "24"},
		{std(ui.Line_Height.XL), "28"},
		{std(ui.Number_Token.Control_Height), "32"},
		{std(ui.Number_Token.Motion_Duration_Fast), "100"},
		{std(ui.Number_Token.Motion_Duration_Normal), "150"},
		{std(ui.Number_Token.Motion_Duration_Slow), "200"},
		{std(ui.Text_Token.Motion_Ease_Standard), EASE},
		{std(ui.Shadow_Token.SM), p.pane_shadow},
		{tokens[.Halo], fmt.tprintf("alpha(%s, %v)", p.focus, p.halo)},
		{tokens[.Edge], ink(p.edge)},
		{tokens[.Well], ink(p.well)},
		{tokens[.Primary_Hover], p.ink_hover},
		{tokens[.Primary_Off], ink(p.primary_off)},
	}
	return ui.make_theme(p.base, set[:])
}

design :: proc() {
	ui.name_tokens(&tokens, "tasks")
	ui.declare(tokens[.Halo], "alpha({focus.ring}, 0.3)")
	ui.declare(tokens[.Edge], "alpha({text.primary}, 0.16)")
	ui.declare(tokens[.Well], "alpha({text.primary}, 0.08)")
	ui.declare(tokens[.Primary], "{text.primary}")
	ui.declare(tokens[.Primary_Hover], "mix({text.primary}, {surface.base}, 0.12)")
	ui.declare(tokens[.Primary_Ink], "{surface.base}")
	ui.declare(tokens[.Primary_Off], "alpha({text.primary}, 0.13)")
	ui.declare(tokens[.Live], "{success}")
	ui.declare(tokens[.Idle], "{text.disabled}")
	metal = theme_of(METAL_DARK)

	button_style = ui.variants(Button,
		base = {
			ui.items(.Center), ui.justify(.Center), ui.shrink(0), ui.weight(.Medium), ui.text_size(.MD),
			ui.active({ui.scale(0.97)}),
			ui.focus_style({ui.outline(RING), ui.outline_color(.Focus_Ring), ui.outline_offset(RING_GAP)}),
		},
		options = {
			.Primary = {
				ui.h(CONTROL_HEIGHT), ui.px(12), ui.rounded(10),
				ui.bg(tokens[.Primary]), ui.color(tokens[.Primary_Ink]), ui.hover({ui.bg(tokens[.Primary_Hover])}),
				ui.disabled_styles({ui.bg(tokens[.Primary_Off]), ui.color(.Text_Disabled)}),
			},
			.Icon = {
				ui.w(ICON_SIZE), ui.h(ICON_SIZE), ui.p(0), ui.rounded(.SM), ui.text_size(.LG),
				ui.bg(ui.rgba(0)), ui.color(.Text_Tertiary), ui.hover({ui.bg(.Hover), ui.color(.Text_Primary)}),
			},
		},
	)
	text_style = ui.variants(Text,
		base = {},
		options = {
			.Title = {ui.text_size(.MD), ui.weight(.Semibold), ui.color(.Text_Primary)},
			.Body = {ui.text_size(.SM), ui.color(.Text_Tertiary)},
			.Caption = {ui.text_size(.XS), ui.color(.Text_Tertiary), ui.tabular()},
		},
	)

	bar_start = ui.computed(proc() -> f64 {
		area, ok := ui.window_titlebar_area()
		return max(f64(area[0]) + 6, BAR_INSET) if ok else BAR_INSET
	})
	bar_end = ui.computed(proc() -> f64 {
		area, ok := ui.window_titlebar_area()
		if !ok {
			return BAR_INSET
		}
		width, _ := ui.window_size()
		return max(f64(ui.get(width)) - f64(area[0] + area[2]) + 6, BAR_INSET)
	})
	bar_height = ui.computed(proc() -> f64 {
		area, ok := ui.window_titlebar_area()
		return max(f64(area[1] + area[3]), BAR_HEIGHT) if ok else BAR_HEIGHT
	})
}

title_bar :: proc(lead, trail: ui.Node) -> ui.Node {
	return ui.row({
		ui.w_full(), ui.h(bar_height), ui.pl(bar_start), ui.pr(bar_end), ui.gap(.Space_2), ui.items(.Center), ui.shrink(0),
		ui.window_drag(),
		lead,
		ui.div({ui.grow(1)}),
		trail,
	})
}

pane :: proc(head, body, foot: ui.Node) -> ui.Node {
	return ui.column({
		ui.grow(1), ui.min_h(0), ui.mx(PANE_INSET), ui.mb(PANE_INSET), ui.rounded(.LG), ui.overflow(.Hidden),
		ui.bg(.Surface_Base), ui.border(1), ui.border_color(.Border), ui.shadow(.SM),
		head,
		body,
		foot,
	})
}

status_pill :: proc(on: ui.Int, label: ui.Str) -> ui.Node {
	return ui.row({
		ui.h(22), ui.px(8), ui.gap(6), ui.items(.Center), ui.rounded(.Full), ui.bg(.Hover),
		ui.div({ui.w(6), ui.h(6), ui.rounded(.Full), ui.animated(.Bg, ui.tween(on, MOTION, EASE, tokens[.Idle], tokens[.Live]))}),
		ui.text({ui.text_size(.XS), ui.color(.Text_Secondary), label}),
	})
}

field :: proc(value: ui.Str, ref: ui.Ref, name, hint: string, submit: proc(text: string)) -> ui.Node {
	return ui.input({
		value, ui.ref(ref), ui.label(name), ui.placeholder(hint), ui.on_submit(submit),
		ui.grow(1), ui.h(CONTROL_HEIGHT), ui.px(10), ui.rounded(10), ui.text_size(.MD),
		ui.bg(ui.rgba(0)), ui.border(1), ui.border_color(.Border_Subtle),
		ui.hover({ui.border_color(.Border)}),
		ui.focus_style({ui.border(1), ui.border_color(.Focus_Ring), ui.outline(RING), ui.outline_color(tokens[.Halo]), ui.outline_offset(0)}),
	})
}

check :: proc(done: ui.Bool, name: ui.Str, toggle: ui.Arg) -> ui.Node {
	return ui.button({
		ui.aria_role("checkbox"), ui.checked(done), ui.aria_label(name), toggle, ui.focusable(false),
		ui.w(CHECK_SIZE), ui.h(CHECK_SIZE), ui.p(0), ui.shrink(0), ui.rounded(4), ui.border(1),
		ui.items(.Center), ui.justify(.Center),
		ui.animated(.Border_Color, ui.tween(done, MOTION_FAST, EASE, tokens[.Edge], ui.Color_Token.Accent)),
		ui.animated(.Bg, ui.tween(done, MOTION_FAST, EASE, ui.rgba(0), ui.Color_Token.Accent)),
		ui.svg({ui.svg_code(CHECK_MARK), ui.w(12), ui.h(12), ui.tint(ui.Color_Token.Accent_Text), ui.animated(.Opacity, ui.tween(done, MOTION_FAST, EASE))}),
	})
}

struck :: proc(text: ui.Str, done: ui.Bool) -> ui.Node {
	return ui.row({
		ui.grow(1), ui.min_w(0), ui.items(.Center),
		ui.div({
			ui.relative(), ui.shrink(1), ui.min_w(0),
			ui.text({ui.truncate(), ui.text_size(.MD), ui.animated(.Color, ui.tween(done, MOTION, EASE, ui.Color_Token.Text_Primary, ui.Color_Token.Text_Tertiary)), text}),
			ui.row({
				ui.absolute(), ui.left(0), ui.right(0), ui.top(0), ui.bottom(0), ui.items(.Center),
				ui.div({ui.w_full(), ui.h(1), ui.bg(.Text_Tertiary), ui.animated(.Opacity, ui.tween(done, MOTION, EASE))}),
			}),
		}),
	})
}

meter :: proc(filled: ui.Num, width: f32) -> ui.Node {
	return ui.div({
		ui.w(width), ui.h(4), ui.shrink(0), ui.rounded(.Full), ui.overflow(.Hidden), ui.bg(.Hover),
		ui.div({ui.h_full(), ui.rounded(.Full), ui.bg(.Text_Secondary), ui.animated(.W, ui.spring(filled, 170, 26))}),
	})
}

appear :: proc(present: ui.Bool, height: f32, child: ui.Node) -> ui.Node {
	return ui.column({
		ui.w_full(), ui.shrink(0), ui.clip_inset(-RING_ROOM, -RING_ROOM, -RING_ROOM, -RING_ROOM),
		ui.animated(.H, ui.tween(present, MOTION_ROW, EASE, f32(0), height)),
		ui.animated(.Opacity, ui.tween(present, MOTION_ROW, EASE)),
		child,
	})
}

selected_ring :: proc() -> ui.Group {
	return ui.focus_style({ui.bg(.Hover), ui.outline(RING), ui.outline_color(.Focus_Ring), ui.outline_offset(SELECTED_GAP)})
}
