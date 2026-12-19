package stats_plugin

import "core:fmt"
import guest "../../../../plugin/guest"
import zp "../../../../plugin/zsp"
import d "../../design"
import m "../../model"
import ui "libs:zgx"
import zc "libs:zsp/client"

main :: proc() {
	guest.ui(view)
}

Stats :: struct {
	client:   ^zc.Client,
	counted:  ui.Str,
	filled:   ui.Num,
	any_done: ui.Bool,
	why:      ui.Str,
}

s: Stats

view :: proc() -> ui.Node {
	d.design()
	s.counted = ui.state("")
	s.filled = ui.state(f64(0))
	s.any_done = ui.state(false)
	s.why = ui.state("")
	s.client = zp.open_given()
	if asking, why := zc.ask(s.client, m.question(), answered); asking == nil {
		ui.set(s.counted, why)
	}
	return ui.row({
		ui.w_full(), ui.items(.Center), ui.gap(10), ui.shrink(0),
		ui.on_cleanup(proc() {
			zp.destroy(s.client)
			s.client = nil
		}),
		d.meter_bar(s.filled),
		d.caption(s.counted),
		ui.div({ui.grow(1)}),
		d.caption(s.why),
		ui.show(s.any_done, proc() -> ui.Node {return d.ghost_button("Clear done", ui.on_click(cleared))}),
	})
}

answered :: proc(_: rawptr, a: ^zc.Answer) {
	if m.seen(a.status) != .Live {
		return
	}
	done := 0
	for r in a.rows {
		done += int(m.done_of(r))
	}
	all := len(a.rows)
	ui.set(s.counted, fmt.tprintf("%d of %d done", done, all))
	ui.set(s.filled, f64(done) / f64(max(all, 1)) * d.METER_WIDTH)
	ui.set(s.any_done, done > 0)
}

cleared :: proc() {
	ui.set(s.why, m.ask_for(s.client, m.CLEAR, nil, proc(_: rawptr, fault: Maybe(zc.Fault)) {
		if s.client != nil {
			f, faulted := fault.?
			ui.set(s.why, m.fault_words(f) if faulted else "")
		}
	}))
}
