package interface

import "core:fmt"
import "core:strings"
import ui "libs:zgx"
import "../sdk"

Act :: struct {
	order:  int,
	action: []byte,
	clear:  ui.Str,
}

field_states: map[string]ui.Str
check_states: map[string]ui.Bool
meter_states: map[string]ui.Num
field_actions: map[string]ui.Str

pool_key :: proc(order: int, key: []byte) -> string {
	return fmt.tprintf("%d %x", order, key)
}

field_state :: proc(order: int, key: []byte) -> ui.Str {
	at := pool_key(order, key)
	if s, pooled := field_states[at]; pooled {
		return s
	}
	s := ui.state("")
	field_states[strings.clone(at)] = s
	return s
}

check_state :: proc(order: int, key: []byte, value: bool) -> ui.Bool {
	at := pool_key(order, key)
	if s, pooled := check_states[at]; pooled {
		if ui.get(s) != value {
			ui.set(s, value)
		}
		return s
	}
	s := ui.state(value)
	check_states[strings.clone(at)] = s
	return s
}

meter_state :: proc(order: int, key: []byte, value: f64) -> ui.Num {
	at := pool_key(order, key)
	if s, pooled := meter_states[at]; pooled {
		if ui.get(s) != value {
			ui.set(s, value)
		}
		return s
	}
	s := ui.state(value)
	meter_states[strings.clone(at)] = s
	return s
}

act_of :: proc(order: int, action: []byte, clear: ui.Str = nil) -> ^Act {
	act := new(Act)
	act^ = {order, slice_clone(action), clear}
	return act
}

fire :: proc(act: ^Act) {
	if value, submits := field_actions[pool_key(act.order, act.action)]; submits {
		send_event(act.order, act.action, ui.get(value))
		ui.set(value, "")
		return
	}
	send_event(act.order, act.action, "")
}

fire_text :: proc(act: ^Act, text: string) {
	send_event(act.order, act.action, text)
	if act.clear != nil {
		ui.set(act.clear, "")
	}
}

compose :: proc(order: int, doc: []byte) -> ui.Node {
	r := sdk.Reader {
		bytes = doc,
	}
	if len(doc) == 0 {
		return ui.div({})
	}
	return compose_node(&r, order)
}

compose_node :: proc(r: ^sdk.Reader, order: int) -> ui.Node {
	kind := sdk.Node_Kind(sdk.get_u8(r))
	if r.bad {
		return ui.div({})
	}
	switch kind {
	case .Column, .Row:
		gap := sdk.get_u8(r)
		pad := sdk.get_u8(r)
		grow := sdk.get_u8(r) == 1
		n := int(sdk.get_u16(r))
		args := make([dynamic]ui.Arg, 0, n + 5, context.temp_allocator)
		append(&args, ui.gap(f32(gap)), ui.p(f32(pad)))
		if grow {
			append(&args, ui.grow(1), ui.min_w(0))
		} else if kind == .Row {
			append(&args, ui.w_full(), ui.items(.Center), ui.shrink(0))
		} else {
			append(&args, ui.w_full(), ui.shrink(0))
		}
		for _ in 0 ..< n {
			if r.bad {
				break
			}
			append(&args, compose_node(r, order))
		}
		if kind == .Row {
			return ui.row(args[:])
		}
		return ui.column(args[:])
	case .Text:
		variant := sdk.Text_Variant(sdk.get_u8(r))
		struck := sdk.get_u8(r) == 1
		text := strings.clone(sdk.get_str16(r))
		switch variant {
		case .Title:
			return ui.text({ui.variant(text_style, Text.Title), text})
		case .Body:
			return ui.text({ui.variant(text_style, Text.Body), text})
		case .Caption:
			return ui.text({ui.variant(text_style, Text.Caption), text})
		case .Mono:
			return ui.text({ui.variant(text_style, Text.Mono), text})
		case .Item:
			return struck_text(text, struck)
		}
		return ui.text({text})
	case .Button:
		variant := sdk.Button_Variant(sdk.get_u8(r))
		label := strings.clone(sdk.get_str16(r))
		action := sdk.get_blob8(r)
		pressed := ui.on_click(fire, act_of(order, action))
		switch variant {
		case .Primary:
			return ui.button({ui.variant(button_style, Button.Primary), pressed, label})
		case .Ghost:
			return ui.button({ui.variant(button_style, Button.Ghost), pressed, label})
		case .Icon:
			return ui.button({ui.variant(button_style, Button.Icon), ui.aria_label(label), ui.tooltip(label), pressed, label})
		}
		return ui.button({pressed, label})
	case .Field:
		key := sdk.get_blob8(r)
		hint := strings.clone(sdk.get_str16(r))
		action := sdk.get_blob8(r)
		value := field_state(order, key)
		at := pool_key(order, action)
		if _, linked := field_actions[at]; !linked {
			field_actions[strings.clone(at)] = value
		}
		act := act_of(order, action, value)
		return ui.input({
			value, ui.label(hint), ui.placeholder(hint), ui.on_submit(fire_text, act),
			ui.grow(1), ui.h(CONTROL_HEIGHT), ui.px(10), ui.rounded(10), ui.text_size(.MD),
			ui.bg(ui.rgba(0)), ui.border(1), ui.border_color(.Border_Subtle),
			ui.hover({ui.border_color(.Border)}),
			ui.focus_style({ui.border(1), ui.border_color(.Focus_Ring), ui.outline(RING), ui.outline_color(tokens[.Halo]), ui.outline_offset(0)}),
		})
	case .Check:
		key := sdk.get_blob8(r)
		checked := sdk.get_u8(r) == 1
		label := strings.clone(sdk.get_str16(r))
		action := sdk.get_blob8(r)
		state := check_state(order, key, checked)
		return check_box(state, label, ui.on_click(fire, act_of(order, action)))
	case .Spacer:
		return ui.div({ui.grow(1)})
	case .Meter:
		key := sdk.get_blob8(r)
		permille := sdk.get_u16(r)
		return meter_bar(meter_state(order, key, f64(permille) / 1000 * METER_WIDTH))
	}
	return ui.div({})
}
