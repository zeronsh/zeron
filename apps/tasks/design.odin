package tasks

import ui "libs:zgx"

Token :: enum {
	Canvas,
	Bar,
	Line,
	Wash,
	Field,
	Field_Line,
	Ink,
	Ink_Soft,
	Ink_Faint,
	Ring,
	Fill,
	Fill_Clear,
	Fill_Ink,
	Track,
	Live,
	Idle,
	Danger,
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

MOTION_FAST :: 140
MOTION :: 240
EASE :: "out(3)"
GROW_EASE :: "outQuint"

BAR_HEIGHT :: 44
BAR_INSET :: 16
CONTROL_HEIGHT :: 40
CHECK_SIZE :: 20
ICON_SIZE :: 28
ROW_HEIGHT :: 44
ARRIVE_MS :: 16

bar_start, bar_end, bar_height: ui.Num

design :: proc() {
	ui.name_tokens(&tokens, "tasks")
	ui.declare(tokens[.Canvas], "{background}")
	ui.declare(tokens[.Bar], "{background}")
	ui.declare(tokens[.Line], "{border.subtle}")
	ui.declare(tokens[.Wash], "alpha({text.primary}, 0.045)")
	ui.declare(tokens[.Field], "alpha({text.primary}, 0.035)")
	ui.declare(tokens[.Field_Line], "alpha({text.primary}, 0.09)")
	ui.declare(tokens[.Ink], "{text.primary}")
	ui.declare(tokens[.Ink_Soft], "{text.secondary}")
	ui.declare(tokens[.Ink_Faint], "{text.tertiary}")
	ui.declare(tokens[.Ring], "alpha({text.primary}, 0.32)")
	ui.declare(tokens[.Fill], "{accent}")
	ui.declare(tokens[.Fill_Clear], "alpha({accent}, 0)")
	ui.declare(tokens[.Fill_Ink], "{accent.text}")
	ui.declare(tokens[.Track], "alpha({text.primary}, 0.06)")
	ui.declare(tokens[.Live], "{success}")
	ui.declare(tokens[.Idle], "{text.disabled}")
	ui.declare(tokens[.Danger], "{danger}")

	button_style = ui.variants(Button,
		base = {ui.rounded(.MD), ui.items(.Center), ui.justify(.Center), ui.shrink(0), ui.active({ui.scale(0.96)})},
		options = {
			.Primary = {
				ui.h(CONTROL_HEIGHT), ui.px(.Space_4), ui.text_size(.SM), ui.weight(.Semibold),
				ui.bg(.Accent), ui.color(.Accent_Text), ui.hover({ui.bg(.Accent_Hover)}),
				ui.disabled({ui.opacity(0.4)}),
			},
			.Icon = {
				ui.w(ICON_SIZE), ui.h(ICON_SIZE), ui.p(0), ui.text_size(.LG),
				ui.bg(ui.rgba(0)), ui.color(tokens[.Ink_Faint]), ui.hover({ui.bg(tokens[.Wash]), ui.color(tokens[.Danger])}),
			},
		},
	)
	text_style = ui.variants(Text,
		base = {},
		options = {
			.Title = {ui.text_size(.MD), ui.weight(.Semibold), ui.color(tokens[.Ink])},
			.Body = {ui.text_size(.SM), ui.color(tokens[.Ink_Soft])},
			.Caption = {ui.text_size(.XS), ui.color(tokens[.Ink_Faint]), ui.tabular()},
		},
	)

	bar_start = ui.computed(proc() -> f64 {
		area, ok := ui.window_titlebar_area()
		return max(f64(area[0]) + 8, BAR_INSET) if ok else BAR_INSET
	})
	bar_end = ui.computed(proc() -> f64 {
		area, ok := ui.window_titlebar_area()
		if !ok {
			return BAR_INSET
		}
		width, _ := ui.window_size()
		return max(f64(ui.get(width)) - f64(area[0] + area[2]) + 8, BAR_INSET)
	})
	bar_height = ui.computed(proc() -> f64 {
		area, ok := ui.window_titlebar_area()
		return max(f64(area[1] + area[3]), BAR_HEIGHT) if ok else BAR_HEIGHT
	})
}

title_bar :: proc(lead, trail: ui.Node) -> ui.Node {
	return ui.row({
		ui.w_full(), ui.h(bar_height), ui.pl(bar_start), ui.pr(bar_end), ui.gap(.Space_2), ui.items(.Center), ui.shrink(0),
		ui.bg(tokens[.Bar]), ui.border_sides(0, 0, 1, 0), ui.border_color(tokens[.Line]), ui.window_drag(),
		lead,
		ui.div({ui.grow(1)}),
		trail,
	})
}

status_pill :: proc(on: ui.Int, label: ui.Str) -> ui.Node {
	return ui.row({
		ui.h(24), ui.px(10), ui.gap(6), ui.items(.Center), ui.rounded(.Full), ui.bg(tokens[.Wash]),
		ui.div({ui.w(7), ui.h(7), ui.rounded(.Full), ui.animated(.Bg, ui.tween(on, MOTION, EASE, tokens[.Idle], tokens[.Live]))}),
		ui.text({ui.variant(text_style, Text.Caption), label}),
	})
}

field :: proc(value: ui.Str, name, hint: string, submit: proc(text: string)) -> ui.Node {
	return ui.input({
		value, ui.label(name), ui.placeholder(hint), ui.on_submit(submit),
		ui.grow(1), ui.h(CONTROL_HEIGHT), ui.px(.Space_3), ui.rounded(.MD), ui.text_size(.MD),
		ui.bg(tokens[.Field]), ui.border(1), ui.border_color(tokens[.Field_Line]),
	})
}

check :: proc(done: ui.Bool, name: ui.Str, toggle: ui.Arg) -> ui.Node {
	return ui.button({
		ui.aria_role("checkbox"), ui.checked(done), ui.aria_label(name), toggle,
		ui.w(CHECK_SIZE), ui.h(CHECK_SIZE), ui.p(0), ui.shrink(0), ui.rounded(.Full), ui.border(1.5),
		ui.items(.Center), ui.justify(.Center), ui.active({ui.scale(0.88)}),
		ui.animated(.Border_Color, ui.tween(done, MOTION_FAST, EASE, tokens[.Ring], tokens[.Fill])),
		ui.animated(.Bg, ui.tween(done, MOTION_FAST, EASE, tokens[.Fill_Clear], tokens[.Fill])),
		ui.text({
			"✓", ui.text_size(.XS), ui.weight(.Bold), ui.color(tokens[.Fill_Ink]),
			ui.animated(.Opacity, ui.tween(done, MOTION_FAST, EASE)),
		}),
	})
}

struck :: proc(text: ui.Str, done: ui.Bool) -> ui.Node {
	return ui.row({
		ui.grow(1), ui.min_w(0), ui.items(.Center),
		ui.div({
			ui.relative(), ui.shrink(1), ui.min_w(0),
			ui.text({ui.truncate(), ui.text_size(.MD), ui.animated(.Color, ui.tween(done, MOTION, EASE, tokens[.Ink], tokens[.Ink_Faint])), text}),
			ui.row({
				ui.absolute(), ui.left(0), ui.right(0), ui.top(0), ui.bottom(0), ui.items(.Center),
				ui.div({
					ui.w_full(), ui.h(1.5), ui.rounded(.Full), ui.bg(tokens[.Ink_Faint]),
					ui.animated(.Opacity, ui.tween(done, MOTION, EASE)),
				}),
			}),
		}),
	})
}

meter :: proc(filled: ui.Num) -> ui.Node {
	return ui.div({
		ui.w_full(), ui.h(2), ui.shrink(0), ui.bg(tokens[.Track]),
		ui.div({ui.h_full(), ui.bg(tokens[.Fill]), ui.animated(.W, ui.spring(filled, 170, 26))}),
	})
}

appear :: proc(present: ui.Bool, height: f32, child: ui.Node) -> ui.Node {
	return ui.column({
		ui.w_full(), ui.overflow(.Hidden), ui.shrink(0),
		ui.animated(.H, ui.tween(present, MOTION, GROW_EASE, f32(0), height)),
		ui.animated(.Opacity, ui.tween(present, MOTION, EASE)),
		child,
	})
}
