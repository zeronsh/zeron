package plugin

import "base:runtime"
import "core:mem"
import "../sdk"

foreign import zp "zp"

@(default_calling_convention = "contextless")
foreign zp {
	zp_log :: proc(at: rawptr, n: i32) ---
	zp_watch :: proc(at: rawptr, n: i32) ---
	zp_render :: proc(at: rawptr, n: i32) ---
	zp_call :: proc(at: rawptr, n: i32) ---
	zp_serve :: proc(at: rawptr, n: i32) ---
	zp_write :: proc(at: rawptr, n: i32) ---
	zp_finish :: proc(call: i64) ---
	zp_refuse :: proc(call: i64) ---
}

INBOX_ROOM :: 256 << 10

@(private)
inbox_bytes: [INBOX_ROOM]u8

@(private)
scratch_bytes: [1 << 20]u8

@(private)
keep_bytes: [512 << 10]u8

@(private)
scratch_arena: mem.Arena

@(private)
keep_arena: mem.Arena

@(export)
zp_inbox :: proc "contextless" () -> i32 {
	return i32(uintptr(&inbox_bytes[0]))
}

inbox :: proc(n: i32) -> []u8 {
	return inbox_bytes[:min(int(n), INBOX_ROOM)]
}

enter :: proc "contextless" () -> runtime.Context {
	context = runtime.default_context()
	mem.arena_init(&scratch_arena, scratch_bytes[:])
	allocator := mem.arena_allocator(&scratch_arena)
	context.allocator = allocator
	context.temp_allocator = allocator
	return context
}

keep :: proc() -> mem.Allocator {
	mem.arena_init(&keep_arena, keep_bytes[:])
	return mem.arena_allocator(&keep_arena)
}

log :: proc(s: string) {
	zp_log(raw_data(s), i32(len(s)))
}

watch :: proc(q: sdk.Question) {
	w: sdk.Writer
	sdk.question_encode(&w, q)
	zp_watch(raw_data(w.bytes), i32(len(w.bytes)))
}

render :: proc(d: ^Doc) {
	close_all(d)
	zp_render(raw_data(d.w.bytes), i32(len(d.w.bytes)))
}

call :: proc(method: string, body: []byte = nil) {
	w: sdk.Writer
	sdk.call_encode(&w, {method, body})
	zp_call(raw_data(w.bytes), i32(len(w.bytes)))
}

serve :: proc(method: string) {
	zp_serve(raw_data(method), i32(len(method)))
}

write :: proc(ops: []sdk.Op) {
	w: sdk.Writer
	sdk.ops_encode(&w, ops)
	zp_write(raw_data(w.bytes), i32(len(w.bytes)))
}

finish :: proc(call: i64) {
	zp_finish(call)
}

refuse :: proc(call: i64) {
	zp_refuse(call)
}

Doc :: struct {
	w:      sdk.Writer,
	open:   [dynamic]int,
	counts: [dynamic]u16,
}

@(private)
grew :: proc(d: ^Doc) {
	if len(d.counts) > 0 {
		d.counts[len(d.counts) - 1] += 1
	}
}

@(private)
begin :: proc(d: ^Doc, kind: sdk.Node_Kind, gap, pad: u8, grow: bool) {
	grew(d)
	sdk.put_u8(&d.w, u8(kind))
	sdk.put_u8(&d.w, gap)
	sdk.put_u8(&d.w, pad)
	sdk.put_u8(&d.w, u8(grow))
	append(&d.open, len(d.w.bytes))
	append(&d.counts, 0)
	sdk.put_u16(&d.w, 0)
}

column :: proc(d: ^Doc, gap: u8 = 0, pad: u8 = 0, grow := false) {
	begin(d, .Column, gap, pad, grow)
}

row :: proc(d: ^Doc, gap: u8 = 0, pad: u8 = 0, grow := false) {
	begin(d, .Row, gap, pad, grow)
}

close :: proc(d: ^Doc) {
	at := pop(&d.open)
	n := pop(&d.counts)
	d.w.bytes[at] = u8(n)
	d.w.bytes[at + 1] = u8(n >> 8)
}

@(private)
close_all :: proc(d: ^Doc) {
	for len(d.open) > 0 {
		close(d)
	}
}

text :: proc(d: ^Doc, variant: sdk.Text_Variant, s: string, struck := false) {
	grew(d)
	sdk.put_u8(&d.w, u8(sdk.Node_Kind.Text))
	sdk.put_u8(&d.w, u8(variant))
	sdk.put_u8(&d.w, u8(struck))
	sdk.put_str16(&d.w, s)
}

button :: proc(d: ^Doc, variant: sdk.Button_Variant, label: string, action: []byte) {
	grew(d)
	sdk.put_u8(&d.w, u8(sdk.Node_Kind.Button))
	sdk.put_u8(&d.w, u8(variant))
	sdk.put_str16(&d.w, label)
	sdk.put_blob8(&d.w, action)
}

field :: proc(d: ^Doc, key: []byte, hint: string, action: []byte) {
	grew(d)
	sdk.put_u8(&d.w, u8(sdk.Node_Kind.Field))
	sdk.put_blob8(&d.w, key)
	sdk.put_str16(&d.w, hint)
	sdk.put_blob8(&d.w, action)
}

check :: proc(d: ^Doc, key: []byte, checked: bool, label: string, action: []byte) {
	grew(d)
	sdk.put_u8(&d.w, u8(sdk.Node_Kind.Check))
	sdk.put_blob8(&d.w, key)
	sdk.put_u8(&d.w, u8(checked))
	sdk.put_str16(&d.w, label)
	sdk.put_blob8(&d.w, action)
}

spacer :: proc(d: ^Doc) {
	grew(d)
	sdk.put_u8(&d.w, u8(sdk.Node_Kind.Spacer))
}

meter :: proc(d: ^Doc, key: []byte, permille: u16) {
	grew(d)
	sdk.put_u8(&d.w, u8(sdk.Node_Kind.Meter))
	sdk.put_blob8(&d.w, key)
	sdk.put_u16(&d.w, permille)
}
