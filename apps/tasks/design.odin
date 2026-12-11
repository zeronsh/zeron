package tasks

import ui "libs:zgx"

Token :: enum {
	Canvas,
	Bar,
	Line,
	Wash,
	Ink,
	Ink_Soft,
	Ink_Faint,
	Live,
	Idle,
}
tokens: [Token]ui.Token

Button :: enum {
	Primary,
	Quiet,
}
button_style: ui.Recipe(Button)

Text :: enum {
	Title,
	Body,
	Caption,
}
text_style: ui.Recipe(Text)

Mark :: enum {
	Open,
	Done,
}
mark_style: ui.Recipe(Mark)

Link :: enum {
	Offline,
	Online,
}
link_style: ui.Recipe(Link)

BAR_HEIGHT :: 44
BAR_INSET :: 16
CONTROL_HEIGHT :: 36
ROW_HEIGHT :: 40

bar_start, bar_end, bar_height: ui.Num

design :: proc() {
	ui.name_tokens(&tokens, "tasks")
	ui.declare(tokens[.Canvas], "{background}")
	ui.declare(tokens[.Bar], "{background}")
	ui.declare(tokens[.Line], "{border.subtle}")
	ui.declare(tokens[.Wash], "alpha({text.primary}, 0.05)")
	ui.declare(tokens[.Ink], "{text.primary}")
	ui.declare(tokens[.Ink_Soft], "{text.secondary}")
	ui.declare(tokens[.Ink_Faint], "{text.tertiary}")
	ui.declare(tokens[.Live], "{success}")
	ui.declare(tokens[.Idle], "{text.disabled}")

	button_style = ui.variants(Button,
		base = {ui.px(.Space_3), ui.rounded(.MD), ui.text_size(.SM), ui.weight(.Medium), ui.items(.Center), ui.justify(.Center)},
		options = {
			.Primary = {ui.h(CONTROL_HEIGHT), ui.bg(.Accent), ui.color(.Accent_Text), ui.hover({ui.bg(.Accent_Hover)}), ui.active({ui.opacity(0.85)})},
			.Quiet = {ui.bg(ui.rgba(0)), ui.color(tokens[.Ink_Faint]), ui.hover({ui.bg(tokens[.Wash]), ui.color(tokens[.Ink])}), ui.active({ui.opacity(0.7)})},
		},
	)
	text_style = ui.variants(Text,
		base = {},
		options = {
			.Title = {ui.text_size(.MD), ui.weight(.Semibold), ui.color(tokens[.Ink])},
			.Body = {ui.text_size(.SM), ui.color(tokens[.Ink_Soft])},
			.Caption = {ui.text_size(.XS), ui.color(tokens[.Ink_Faint])},
		},
	)
	mark_style = ui.variants(Mark,
		base = {ui.text_size(.MD)},
		options = {.Open = {ui.color(tokens[.Ink])}, .Done = {ui.color(tokens[.Ink_Faint])}},
	)
	link_style = ui.variants(Link,
		base = {ui.w(8), ui.h(8), ui.rounded(.Full)},
		options = {.Offline = {ui.bg(tokens[.Idle])}, .Online = {ui.bg(tokens[.Live])}},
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
		ui.w_full(), ui.h(bar_height), ui.pl(bar_start), ui.pr(bar_end), ui.gap(.Space_2), ui.items(.Center),
		ui.bg(tokens[.Bar]), ui.border_sides(0, 0, 1, 0), ui.border_color(tokens[.Line]), ui.window_drag(),
		lead,
		ui.div({ui.grow(1)}),
		trail,
	})
}
