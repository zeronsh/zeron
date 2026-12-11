package stats_plugin

import "core:fmt"
import zp "../../plugin"
import "../../sdk"

LIST :: "todos"
DONE_SLOT :: 17

ACT_CLEAR :: 0

@(export)
zp_place :: proc "contextless" () -> i32 {
	return 900
}

@(export)
zp_ui :: proc "contextless" () {
	context = zp.enter()
	columns := make([]sdk.Asked_Column, 1)
	columns[0] = {DONE_SLOT, .Flag}
	zp.watch({list = LIST, limit = 1000, columns = columns})
	d: zp.Doc
	zp.row(&d, gap = 8)
	zp.render(&d)
}

@(export)
zp_rows :: proc "contextless" (n: i32) {
	context = zp.enter()
	r := sdk.Reader {
		bytes = zp.inbox(n),
	}
	rows := sdk.rows_decode(&r, 1)
	if r.bad || rows.status != .Live {
		return
	}
	done := 0
	for row in rows.rows {
		if flag, _ := row.values[0].(bool); flag {
			done += 1
		}
	}
	all := len(rows.rows)
	d: zp.Doc
	zp.row(&d, gap = 10)
	zp.meter(&d, {0}, u16(done * 1000 / max(all, 1)))
	zp.text(&d, .Caption, fmt.tprintf("%d of %d done", done, all))
	zp.spacer(&d)
	if done > 0 {
		zp.button(&d, .Ghost, "Clear done", {ACT_CLEAR})
	}
	zp.render(&d)
}

@(export)
zp_event :: proc "contextless" (n: i32) {
	context = zp.enter()
	r := sdk.Reader {
		bytes = zp.inbox(n),
	}
	e := sdk.event_decode(&r)
	if !r.bad && len(e.action) == 1 && e.action[0] == ACT_CLEAR {
		zp.call("todo.clear")
	}
}
