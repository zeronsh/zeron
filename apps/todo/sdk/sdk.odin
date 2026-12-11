package sdk

Id :: [16]u8

Column_Kind :: enum u8 {
	Text,
	Flag,
}

Asked_Column :: struct {
	slot: u8,
	kind: Column_Kind,
}

Question :: struct {
	list:    string,
	limit:   u32,
	columns: []Asked_Column,
}

Row_Status :: enum u8 {
	Loading,
	Live,
	Denied,
	Faulty,
}

Value :: union {
	string,
	bool,
}

Row :: struct {
	id:     Id,
	values: []Value,
}

Rows :: struct {
	status: Row_Status,
	total:  u32,
	rows:   []Row,
}

Node_Kind :: enum u8 {
	Column,
	Row,
	Text,
	Button,
	Field,
	Check,
	Spacer,
	Meter,
}

Text_Variant :: enum u8 {
	Title,
	Body,
	Caption,
	Mono,
	Item,
}

Button_Variant :: enum u8 {
	Primary,
	Ghost,
	Icon,
}

Op_Kind :: enum u8 {
	Insert,
	Set_Flag,
	Remove,
}

Op :: struct {
	kind: Op_Kind,
	id:   Id,
	slot: u8,
	flag: bool,
	list: string,
	text: string,
}

Event :: struct {
	action: []byte,
	text:   string,
}

Call :: struct {
	method: string,
	body:   []byte,
}

Writer :: struct {
	bytes: [dynamic]u8,
}

put_u8 :: proc(w: ^Writer, v: u8) {
	append(&w.bytes, v)
}

put_u16 :: proc(w: ^Writer, v: u16) {
	append(&w.bytes, u8(v), u8(v >> 8))
}

put_u32 :: proc(w: ^Writer, v: u32) {
	append(&w.bytes, u8(v), u8(v >> 8), u8(v >> 16), u8(v >> 24))
}

put_u64 :: proc(w: ^Writer, v: u64) {
	put_u32(w, u32(v))
	put_u32(w, u32(v >> 32))
}

put_str8 :: proc(w: ^Writer, s: string) {
	n := min(len(s), 255)
	put_u8(w, u8(n))
	append(&w.bytes, s[:n])
}

put_str16 :: proc(w: ^Writer, s: string) {
	n := min(len(s), 1 << 16 - 1)
	put_u16(w, u16(n))
	append(&w.bytes, s[:n])
}

put_blob8 :: proc(w: ^Writer, b: []byte) {
	n := min(len(b), 255)
	put_u8(w, u8(n))
	append(&w.bytes, ..b[:n])
}

put_id :: proc(w: ^Writer, id: Id) {
	id := id
	append(&w.bytes, ..id[:])
}

Reader :: struct {
	bytes: []u8,
	at:    int,
	bad:   bool,
}

take :: proc(r: ^Reader, n: int) -> []u8 {
	if r.bad || r.at + n > len(r.bytes) {
		r.bad = true
		return nil
	}
	b := r.bytes[r.at:r.at + n]
	r.at += n
	return b
}

get_u8 :: proc(r: ^Reader) -> u8 {
	b := take(r, 1)
	if r.bad {
		return 0
	}
	return b[0]
}

get_u16 :: proc(r: ^Reader) -> u16 {
	b := take(r, 2)
	if r.bad {
		return 0
	}
	return u16(b[0]) | u16(b[1]) << 8
}

get_u32 :: proc(r: ^Reader) -> u32 {
	b := take(r, 4)
	if r.bad {
		return 0
	}
	return u32(b[0]) | u32(b[1]) << 8 | u32(b[2]) << 16 | u32(b[3]) << 24
}

get_u64 :: proc(r: ^Reader) -> u64 {
	low := get_u32(r)
	return u64(low) | u64(get_u32(r)) << 32
}

get_str8 :: proc(r: ^Reader) -> string {
	return string(take(r, int(get_u8(r))))
}

get_str16 :: proc(r: ^Reader) -> string {
	return string(take(r, int(get_u16(r))))
}

get_blob8 :: proc(r: ^Reader) -> []u8 {
	return take(r, int(get_u8(r)))
}

get_id :: proc(r: ^Reader) -> (id: Id) {
	copy(id[:], take(r, 16))
	return
}

question_encode :: proc(w: ^Writer, q: Question) {
	put_str8(w, q.list)
	put_u32(w, q.limit)
	put_u8(w, u8(len(q.columns)))
	for c in q.columns {
		put_u8(w, c.slot)
		put_u8(w, u8(c.kind))
	}
}

question_decode :: proc(r: ^Reader, allocator := context.allocator) -> (q: Question) {
	q.list = get_str8(r)
	q.limit = get_u32(r)
	columns := make([dynamic]Asked_Column, allocator)
	count := int(get_u8(r))
	for _ in 0 ..< count {
		slot := get_u8(r)
		kind := Column_Kind(get_u8(r))
		append(&columns, Asked_Column{slot, kind})
	}
	q.columns = columns[:]
	return
}

rows_encode :: proc(w: ^Writer, rows: Rows) {
	put_u8(w, u8(rows.status))
	put_u32(w, rows.total)
	put_u32(w, u32(len(rows.rows)))
	for row in rows.rows {
		put_id(w, row.id)
		for value in row.values {
			switch v in value {
			case string:
				put_u8(w, u8(Column_Kind.Text))
				put_str16(w, v)
			case bool:
				put_u8(w, u8(Column_Kind.Flag))
				put_u8(w, u8(v))
			case:
				put_u8(w, u8(Column_Kind.Flag))
				put_u8(w, 0)
			}
		}
	}
}

rows_decode :: proc(r: ^Reader, columns: int, allocator := context.allocator) -> (rows: Rows) {
	rows.status = Row_Status(get_u8(r))
	rows.total = get_u32(r)
	count := int(get_u32(r))
	if count > 1 << 16 {
		r.bad = true
		return
	}
	all := make([dynamic]Row, allocator)
	for _ in 0 ..< count {
		row := Row {
			id     = get_id(r),
			values = make([]Value, columns, allocator),
		}
		for i in 0 ..< columns {
			switch Column_Kind(get_u8(r)) {
			case .Text:
				row.values[i] = get_str16(r)
			case .Flag:
				row.values[i] = get_u8(r) == 1
			}
		}
		if r.bad {
			return
		}
		append(&all, row)
	}
	rows.rows = all[:]
	return
}

ops_encode :: proc(w: ^Writer, ops: []Op) {
	put_u8(w, u8(len(ops)))
	for op in ops {
		put_u8(w, u8(op.kind))
		switch op.kind {
		case .Insert:
			put_str8(w, op.list)
			put_u8(w, op.slot)
			put_str16(w, op.text)
		case .Set_Flag:
			put_id(w, op.id)
			put_u8(w, op.slot)
			put_u8(w, u8(op.flag))
		case .Remove:
			put_id(w, op.id)
		}
	}
}

ops_decode :: proc(r: ^Reader, allocator := context.allocator) -> []Op {
	ops := make([dynamic]Op, allocator)
	count := int(get_u8(r))
	for _ in 0 ..< count {
		op := Op {
			kind = Op_Kind(get_u8(r)),
		}
		switch op.kind {
		case .Insert:
			op.list = get_str8(r)
			op.slot = get_u8(r)
			op.text = get_str16(r)
		case .Set_Flag:
			op.id = get_id(r)
			op.slot = get_u8(r)
			op.flag = get_u8(r) == 1
		case .Remove:
			op.id = get_id(r)
		}
		if r.bad {
			return nil
		}
		append(&ops, op)
	}
	return ops[:]
}

event_encode :: proc(w: ^Writer, e: Event) {
	put_blob8(w, e.action)
	put_str16(w, e.text)
}

event_decode :: proc(r: ^Reader) -> (e: Event) {
	e.action = get_blob8(r)
	e.text = get_str16(r)
	return
}

call_encode :: proc(w: ^Writer, c: Call) {
	put_str8(w, c.method)
	append(&w.bytes, ..c.body)
}

call_decode :: proc(r: ^Reader) -> (c: Call) {
	c.method = get_str8(r)
	c.body = r.bytes[r.at:] if !r.bad else nil
	return
}
