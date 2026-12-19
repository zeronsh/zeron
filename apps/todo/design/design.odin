package todo_design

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
	Ghost,
	Icon,
}
button_style: ui.Recipe(Button)

Text :: enum {
	Title,
	Body,
	Caption,
	Mono,
}
text_style: ui.Recipe(Text)

metal: ui.Theme

EASE :: "cubicBezier(.16, 1, .3, 1)"
MOTION_FAST :: 100
MOTION :: 150

BAR_HEIGHT :: 44
BAR_INSET :: 14
PANE_INSET :: 8
CONTROL_HEIGHT :: 32
CHECK_SIZE :: 16
ICON_SIZE :: 24
RING :: 2
RING_GAP :: 1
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

designed: bool

design :: proc() {
	if designed {
		return
	}
	designed = true
	ui.name_tokens(&tokens, "todo")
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
			.Ghost = {
				ui.h(28), ui.px(10), ui.rounded(.MD), ui.text_size(.SM),
				ui.bg(ui.rgba(0)), ui.border(1), ui.border_color(.Border),
				ui.color(.Text_Secondary), ui.hover({ui.bg(.Hover), ui.color(.Text_Primary)}),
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
			.Mono = {ui.text_size(.XS), ui.color(.Text_Tertiary), ui.font(.Mono)},
		},
	)

}

chrome :: proc() {
	if bar_start != nil {
		return
	}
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

pane :: proc(body: ui.Node) -> ui.Node {
	return ui.column({
		ui.grow(1), ui.min_h(0), ui.mx(PANE_INSET), ui.mb(PANE_INSET), ui.rounded(.LG), ui.overflow(.Hidden),
		ui.bg(.Surface_Base), ui.border(1), ui.border_color(.Border), ui.shadow(.SM),
		body,
	})
}

status_pill :: proc(on: ui.Int, label: ui.Str) -> ui.Node {
	return ui.row({
		ui.h(22), ui.px(8), ui.gap(6), ui.items(.Center), ui.rounded(.Full), ui.bg(.Hover),
		ui.div({ui.w(6), ui.h(6), ui.rounded(.Full), ui.animated(.Bg, ui.tween(on, MOTION, EASE, tokens[.Idle], tokens[.Live]))}),
		ui.text({ui.text_size(.XS), ui.color(.Text_Secondary), label}),
	})
}

check_box :: proc(done: ui.Bool, label: string, press: ui.Arg) -> ui.Node {
	return ui.button({
		ui.aria_role("checkbox"), ui.checked(done), ui.aria_label(label), press,
		ui.w(CHECK_SIZE), ui.h(CHECK_SIZE), ui.p(0), ui.shrink(0), ui.rounded(4), ui.border(1),
		ui.items(.Center), ui.justify(.Center),
		ui.animated(.Border_Color, ui.tween(done, MOTION_FAST, EASE, tokens[.Edge], ui.Color_Token.Accent)),
		ui.animated(.Bg, ui.tween(done, MOTION_FAST, EASE, ui.rgba(0), ui.Color_Token.Accent)),
		ui.svg({ui.svg_code(CHECK_MARK), ui.w(12), ui.h(12), ui.tint(ui.Color_Token.Accent_Text), ui.animated(.Opacity, ui.tween(done, MOTION_FAST, EASE))}),
	})
}

struck_text :: proc(s: ui.Arg, struck: ui.Bool, press: ui.Arg = nil) -> ui.Node {
	return ui.div({
		ui.relative(), ui.shrink(1), ui.min_w(0), press,
		ui.text({
			ui.truncate(), ui.text_size(.MD),
			ui.animated(.Color, ui.tween(struck, MOTION_FAST, EASE, ui.Color_Token.Text_Primary, ui.Color_Token.Text_Tertiary)),
			s,
		}),
		ui.row({
			ui.absolute(), ui.left(0), ui.right(0), ui.top(0), ui.bottom(0), ui.items(.Center),
			ui.div({ui.w_full(), ui.h(1), ui.bg(.Text_Tertiary), ui.animated(.Opacity, ui.tween(struck, MOTION_FAST, EASE))}),
		}),
	})
}

meter_bar :: proc(filled: ui.Num) -> ui.Node {
	return ui.div({
		ui.w(METER_WIDTH), ui.h(4), ui.shrink(0), ui.rounded(.Full), ui.overflow(.Hidden), ui.bg(.Hover),
		ui.div({ui.h_full(), ui.rounded(.Full), ui.bg(.Text_Secondary), ui.animated(.W, ui.spring(filled, 170, 26))}),
	})
}

field :: proc(value: ui.Str, hint: string, submit: ui.Arg) -> ui.Node {
	return ui.input({
		value, ui.label(hint), ui.placeholder(hint), submit,
		ui.grow(1), ui.h(CONTROL_HEIGHT), ui.px(10), ui.rounded(10), ui.text_size(.MD),
		ui.bg(ui.rgba(0)), ui.border(1), ui.border_color(.Border_Subtle),
		ui.hover({ui.border_color(.Border)}),
		ui.focus_style({ui.border(1), ui.border_color(.Focus_Ring), ui.outline(RING), ui.outline_color(tokens[.Halo]), ui.outline_offset(0)}),
	})
}

primary_button :: proc(label: string, press: ui.Arg) -> ui.Node {
	return ui.button({ui.variant(button_style, Button.Primary), press, label})
}

ghost_button :: proc(label: string, press: ui.Arg) -> ui.Node {
	return ui.button({ui.variant(button_style, Button.Ghost), press, label})
}

icon_button :: proc(label, icon: string, press: ui.Arg) -> ui.Node {
	return ui.button({ui.variant(button_style, Button.Icon), ui.aria_label(label), ui.tooltip(label), press, icon})
}

title :: proc(s: ui.Arg) -> ui.Node {
	return ui.text({ui.variant(text_style, Text.Title), s})
}

caption :: proc(s: ui.Arg) -> ui.Node {
	return ui.text({ui.variant(text_style, Text.Caption), s})
}

word :: proc(head, body: ui.Arg) -> ui.Node {
	return ui.column({
		ui.w_full(), ui.p(24), ui.gap(4), ui.shrink(0),
		ui.text({ui.variant(text_style, Text.Title), head}),
		ui.text({ui.variant(text_style, Text.Body), body}),
	})
}

slot :: proc(name: string, divided := false) -> ui.Node {
	if !divided {
		return ui.column({ui.id(name), ui.w_full(), ui.shrink(0), ui.p(10), ui.gap(8)})
	}
	return ui.column({
		ui.id(name), ui.w_full(), ui.shrink(0), ui.p(10), ui.gap(8),
		ui.border_sides(1, 0, 0, 0), ui.border_color(.Border_Subtle),
	})
}
