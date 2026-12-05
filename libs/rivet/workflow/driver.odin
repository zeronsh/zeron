package workflow

import "base:runtime"
import "core:slice"
import "core:sync"
import "core:time"
import "libs:rivet"

Row :: struct {
	key:   []byte,
	value: []byte,
}

Key_Range :: struct {
	start: []byte,
	end:   []byte,
}

Removal :: struct {
	keys:   [][]byte,
	ranges: []Key_Range,
}

Wait_Result :: enum {
	Elapsed,
	Aborted,
	Released,
}

Job :: struct {
	run: proc(ctx: ^rivet.Context, arg: rawptr),
	arg: rawptr,
}

Driver :: struct {
	data:        rawptr,
	ctx:         ^rivet.Context,
	workflow_id: string,
	load:        proc(data: rawptr, allocator: runtime.Allocator) -> ([]Row, rivet.Error),
	write:       proc(data: rawptr, rows: []Row) -> rivet.Error,
	remove:      proc(data: rawptr, removal: Removal) -> rivet.Error,
	set_wake_at: proc(data: rawptr, wake_at: Maybe(i64)) -> rivet.Error,
	now:         proc(data: rawptr) -> i64,
	wait_until:  proc(data: rawptr, deadline: i64, release: bool) -> Wait_Result,
	aborted:     proc(data: rawptr) -> bool,
	spawn:       proc(data: rawptr, job: Job) -> bool,
}

Memory_Driver :: struct {
	mutex:       sync.Mutex,
	rows:        map[string][]byte,
	wake_at:     Maybe(i64),
	offset_ms:   i64,
	release:     bool,
	abort:       bool,
	ctx:         rivet.Context,
	writes:      int,
	removals:    int,
	fail_writes: bool,
}

memory_driver :: proc(memory: ^Memory_Driver, workflow_id := "memory") -> Driver {
	if memory.rows == nil {
		memory.rows = make(map[string][]byte, runtime.heap_allocator())
	}
	return {
		data = memory,
		ctx = &memory.ctx,
		workflow_id = workflow_id,
		load = memory_load,
		write = memory_write,
		remove = memory_remove,
		set_wake_at = memory_set_wake_at,
		now = memory_now,
		wait_until = memory_wait_until,
		aborted = memory_aborted,
		spawn = memory_spawn,
	}
}

memory_destroy :: proc(memory: ^Memory_Driver) {
	heap := runtime.heap_allocator()
	for key, value in memory.rows {
		delete(key, heap)
		delete(value, heap)
	}
	delete(memory.rows)
	memory.rows = nil
}

memory_put :: proc(memory: ^Memory_Driver, key: []byte, value: []byte) {
	sync.mutex_guard(&memory.mutex)
	memory_put_locked(memory, key, value)
}

memory_get :: proc(memory: ^Memory_Driver, key: []byte) -> (value: []byte, found: bool) {
	sync.mutex_guard(&memory.mutex)
	return memory.rows[string(key)]
}

memory_snapshot :: proc(memory: ^Memory_Driver, allocator := context.allocator) -> []Row {
	sync.mutex_guard(&memory.mutex)
	rows := make([]Row, len(memory.rows), allocator)
	index := 0
	for key, value in memory.rows {
		rows[index] = {key = clone_bytes(transmute([]byte)key, allocator), value = clone_bytes(value, allocator)}
		index += 1
	}
	slice.sort_by(rows, proc(a, b: Row) -> bool {
		return string(a.key) < string(b.key)
	})
	return rows
}

memory_advance :: proc(memory: ^Memory_Driver, delta_ms: i64) {
	sync.atomic_add(&memory.offset_ms, delta_ms)
}

@(private)
memory_put_locked :: proc(memory: ^Memory_Driver, key: []byte, value: []byte) {
	heap := runtime.heap_allocator()
	if existing, found := &memory.rows[string(key)]; found {
		delete(existing^, heap)
		existing^ = clone_bytes(value, heap)
		return
	}
	memory.rows[clone_string(string(key), heap)] = clone_bytes(value, heap)
}

@(private)
memory_delete_locked :: proc(memory: ^Memory_Driver, key: string) {
	if key not_in memory.rows {
		return
	}
	heap := runtime.heap_allocator()
	stored_key, value := delete_key(&memory.rows, key)
	delete(stored_key, heap)
	delete(value, heap)
}

@(private)
memory_load :: proc(data: rawptr, allocator: runtime.Allocator) -> ([]Row, rivet.Error) {
	return memory_snapshot((^Memory_Driver)(data), allocator), nil
}

@(private)
memory_write :: proc(data: rawptr, rows: []Row) -> rivet.Error {
	memory := (^Memory_Driver)(data)
	sync.mutex_guard(&memory.mutex)
	if memory.fail_writes {
		return rivet.Transport_Error.Failed
	}
	for row in rows {
		memory_put_locked(memory, row.key, row.value)
	}
	memory.writes += 1
	return nil
}

@(private)
memory_remove :: proc(data: rawptr, removal: Removal) -> rivet.Error {
	memory := (^Memory_Driver)(data)
	sync.mutex_guard(&memory.mutex)
	for key in removal.keys {
		memory_delete_locked(memory, string(key))
	}
	doomed := make([dynamic]string, context.temp_allocator)
	for range in removal.ranges {
		for key in memory.rows {
			if key >= string(range.start) && key < string(range.end) {
				append(&doomed, key)
			}
		}
	}
	for key in doomed {
		memory_delete_locked(memory, key)
	}
	memory.removals += 1
	return nil
}

@(private)
memory_set_wake_at :: proc(data: rawptr, wake_at: Maybe(i64)) -> rivet.Error {
	memory := (^Memory_Driver)(data)
	sync.mutex_guard(&memory.mutex)
	memory.wake_at = wake_at
	return nil
}

@(private)
memory_now :: proc(data: rawptr) -> i64 {
	memory := (^Memory_Driver)(data)
	return wall_ms() + sync.atomic_load(&memory.offset_ms)
}

@(private)
memory_wait_until :: proc(data: rawptr, deadline: i64, release: bool) -> Wait_Result {
	memory := (^Memory_Driver)(data)
	if sync.atomic_load(&memory.abort) {
		return .Aborted
	}
	if release && sync.atomic_load(&memory.release) {
		return .Released
	}
	remaining := deadline - memory_now(data)
	if remaining > 0 {
		sync.atomic_add(&memory.offset_ms, remaining)
	}
	return .Elapsed
}

@(private)
memory_aborted :: proc(data: rawptr) -> bool {
	return sync.atomic_load(&(^Memory_Driver)(data).abort)
}

@(private)
memory_spawn :: proc(data: rawptr, job: Job) -> bool {
	Start :: struct {
		job: Job,
		ctx: ^rivet.Context,
	}
	start := new(Start, runtime.heap_allocator())
	start^ = {job = job, ctx = &(^Memory_Driver)(data).ctx}
	worker := start_thread(proc(arg: rawptr) {
		start := (^Start)(arg)
		job, ctx := start.job, start.ctx
		free(start, runtime.heap_allocator())
		job.run(ctx, job.arg)
	}, start, self_cleanup = true)
	if worker == nil {
		free(start, runtime.heap_allocator())
		return false
	}
	return true
}

@(private)
wall_ms :: proc() -> i64 {
	return time.to_unix_nanoseconds(time.now()) / 1_000_000
}
