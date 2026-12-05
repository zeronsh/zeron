package workflow

import "base:runtime"
import "core:mem"
import "core:mem/virtual"
import "core:sync"
import "core:thread"
import "core:time"
import "libs:rivet"

@(private)
ABORT_POLL :: 100 * time.Millisecond
@(private)
IDLE_WAIT :: time.Hour

@(private)
Signal :: struct {
	mutex: sync.Mutex,
	cond:  sync.Cond,
	refs:  i32,
}

@(private)
signal_new :: proc() -> ^Signal {
	signal := new(Signal, runtime.heap_allocator())
	signal.refs = 1
	return signal
}

@(private)
signal_retain :: proc(signal: ^Signal) {
	sync.atomic_add(&signal.refs, 1)
}

@(private)
signal_release :: proc(signal: ^Signal) {
	if sync.atomic_sub(&signal.refs, 1) == 1 {
		free(signal, runtime.heap_allocator())
	}
}

@(private)
signal_broadcast :: proc(signal: ^Signal) {
	sync.mutex_lock(&signal.mutex)
	sync.cond_broadcast(&signal.cond)
	sync.mutex_unlock(&signal.mutex)
}

@(private)
Scope :: struct {
	arena:  virtual.Arena,
	refs:   i32,
	parent: ^Scope,
}

@(private)
scope_open :: proc(parent: ^Scope) -> ^Scope {
	scope := new(Scope, runtime.heap_allocator())
	if virtual.arena_init_growing(&scope.arena) != nil {
		free(scope, runtime.heap_allocator())
		return nil
	}
	scope.refs = 1
	scope.parent = parent
	if parent != nil {
		scope_retain(parent)
	}
	return scope
}

@(private)
scope_retain :: proc(scope: ^Scope) {
	sync.atomic_add(&scope.refs, 1)
}

@(private)
scope_release :: proc(scope: ^Scope) {
	if scope == nil {
		return
	}
	if sync.atomic_sub(&scope.refs, 1) == 1 {
		parent := scope.parent
		virtual.arena_destroy(&scope.arena)
		free(scope, runtime.heap_allocator())
		scope_release(parent)
	}
}

@(private)
scope_allocator :: proc(scope: ^Scope) -> runtime.Allocator {
	return virtual.arena_allocator(&scope.arena)
}

@(private)
Cancel :: struct {
	parent:    ^Cancel,
	cancelled: bool,
}

@(private)
is_cancelled :: proc(cancel: ^Cancel) -> bool {
	for current := cancel; current != nil; current = current.parent {
		if sync.atomic_load(&current.cancelled) {
			return true
		}
	}
	return false
}

@(private)
Body_Invoke :: proc(payload: rawptr, ctx: ^rivet.Context) -> (output: Maybe([]byte), err: rivet.Error)

@(private)
Body_Outcome :: enum {
	Done,
	Timed_Out,
	Cancelled,
	Aborted,
	Unavailable,
}

@(private)
Body_Block :: struct {
	refs:    i32,
	signal:  ^Signal,
	invoke:  Body_Invoke,
	release: proc(payload: rawptr),
	payload: rawptr,
	logger:  runtime.Logger,
	done:    bool,
	output:  Maybe([]byte),
	err:     rivet.Error,
	keep:    ^Scope,
}

@(private)
run_body :: proc(wf: ^Workflow, invoke: Body_Invoke, payload: rawptr, payload_size: int, timeout: time.Duration, abort_aware := false, release: proc(payload: rawptr) = nil) -> (outcome: Body_Outcome, output: Maybe([]byte), err: rivet.Error) {
	runner := wf.runner
	if timeout <= 0 && wf.cancel == nil && !abort_aware {
		output, err = invoke_scoped(invoke, payload, runner.driver.ctx, context.allocator)
		if release != nil {
			release(payload)
		}
		return .Done, output, err
	}
	heap := runtime.heap_allocator()
	block := new(Body_Block, heap)
	block.refs = 2
	block.signal = runner.signal
	block.invoke = invoke
	block.release = release
	block.logger = context.logger
	copied, _ := mem.alloc(max(payload_size, 1), 16, heap)
	mem.copy(copied, payload, payload_size)
	block.payload = copied
	signal_retain(runner.signal)
	if !runner.driver.spawn(runner.driver.data, Job{run = body_main, arg = block}) {
		block_release(block)
		block_release(block)
		return .Unavailable, nil, nil
	}
	started := time.tick_now()
	signal := runner.signal
	sync.mutex_lock(&signal.mutex)
	outcome = .Done
	for !block.done {
		if is_cancelled(wf.cancel) {
			outcome = .Cancelled
			break
		}
		if abort_aware && runner.driver.aborted(runner.driver.data) {
			outcome = .Aborted
			break
		}
		wait := IDLE_WAIT
		if timeout > 0 {
			remaining := timeout - time.tick_since(started)
			if remaining <= 0 {
				outcome = .Timed_Out
				break
			}
			wait = min(wait, remaining)
		}
		if abort_aware {
			wait = min(wait, ABORT_POLL)
		}
		sync.cond_wait_with_timeout(&signal.cond, &signal.mutex, wait)
	}
	if block.done {
		outcome = .Done
		output = clone_maybe_bytes(block.output, context.allocator)
		err = clone_rivet_error(block.err, context.allocator)
	} else if wf.scope != nil {
		scope_retain(wf.scope)
		block.keep = wf.scope
	}
	sync.mutex_unlock(&signal.mutex)
	block_release(block)
	return
}

@(private)
invoke_scoped :: proc(invoke: Body_Invoke, payload: rawptr, ctx: ^rivet.Context, allocator: runtime.Allocator) -> (output: Maybe([]byte), err: rivet.Error) {
	arena: virtual.Arena
	if virtual.arena_init_growing(&arena) != nil {
		return nil, rivet.Codec_Error.Encode_Failed
	}
	defer virtual.arena_destroy(&arena)
	result, failure := invoke_in(&arena, invoke, payload, ctx)
	return clone_maybe_bytes(result, allocator), clone_rivet_error(failure, allocator)
}

@(private)
invoke_in :: proc(arena: ^virtual.Arena, invoke: Body_Invoke, payload: rawptr, ctx: ^rivet.Context) -> (output: Maybe([]byte), err: rivet.Error) {
	context.allocator = virtual.arena_allocator(arena)
	return invoke(payload, ctx)
}

@(private)
body_main :: proc(ctx: ^rivet.Context, arg: rawptr) {
	block := (^Body_Block)(arg)
	context.logger = block.logger
	heap := runtime.heap_allocator()
	output, err := invoke_scoped(block.invoke, block.payload, ctx, heap)
	signal := block.signal
	sync.mutex_lock(&signal.mutex)
	block.done = true
	block.output = output
	block.err = err
	keep := block.keep
	block.keep = nil
	sync.cond_broadcast(&signal.cond)
	sync.mutex_unlock(&signal.mutex)
	scope_release(keep)
	block_release(block)
}

@(private)
block_release :: proc(block: ^Body_Block) {
	if sync.atomic_sub(&block.refs, 1) != 1 {
		return
	}
	heap := runtime.heap_allocator()
	free_maybe_bytes(&block.output, heap)
	free_rivet_error(&block.err, heap)
	if block.release != nil {
		block.release(block.payload)
	}
	mem.free(block.payload, heap)
	signal_release(block.signal)
	free(block, heap)
}

@(private)
Thread_Start :: struct {
	run: proc(arg: rawptr),
	arg: rawptr,
}

@(private)
start_thread :: proc(run: proc(arg: rawptr), arg: rawptr, self_cleanup := false) -> ^thread.Thread {
	context.allocator = runtime.heap_allocator()
	return thread.create_and_start_with_poly_data(Thread_Start{run = run, arg = arg}, proc(start: Thread_Start) {
		defer release_thread_temp()
		start.run(start.arg)
	}, context, self_cleanup = self_cleanup)
}

@(private)
release_thread_temp :: proc() {
	if context.temp_allocator.procedure == runtime.default_temp_allocator_proc {
		runtime.default_temp_allocator_destroy((^runtime.Default_Temp_Allocator)(context.temp_allocator.data))
	}
}

@(private)
finish_thread :: proc(worker: ^thread.Thread) {
	thread.join(worker)
	thread.destroy(worker)
}

@(private)
clone_maybe_bytes :: proc(value: Maybe([]byte), allocator: runtime.Allocator) -> Maybe([]byte) {
	bytes, present := value.?
	if !present {
		return nil
	}
	copied := make([]byte, len(bytes), allocator)
	copy(copied, bytes)
	return copied
}

@(private)
clone_rivet_error :: proc(err: rivet.Error, allocator: runtime.Allocator) -> rivet.Error {
	remote, is_remote := err.(rivet.Remote_Error)
	if !is_remote {
		return err
	}
	copied := rivet.Remote_Error {
		status   = remote.status,
		group    = clone_string(remote.group, allocator),
		code     = clone_string(remote.code, allocator),
		message  = clone_string(remote.message, allocator),
		metadata = clone_bytes(remote.metadata, allocator),
	}
	if actor, has_actor := remote.actor.?; has_actor {
		specifier := rivet.Actor_Specifier {
			actor_id   = clone_string(actor.actor_id, allocator),
			generation = actor.generation,
		}
		if key, has_key := actor.key.?; has_key {
			specifier.key = clone_string(key, allocator)
		}
		copied.actor = specifier
	}
	return copied
}

@(private)
free_rivet_error :: proc(err: ^rivet.Error, allocator: runtime.Allocator) {
	if remote, is_remote := err.(rivet.Remote_Error); is_remote {
		delete(remote.group, allocator)
		delete(remote.code, allocator)
		delete(remote.message, allocator)
		delete(remote.metadata, allocator)
		if actor, has_actor := remote.actor.?; has_actor {
			delete(actor.actor_id, allocator)
			if key, has_key := actor.key.?; has_key {
				delete(key, allocator)
			}
		}
	}
	err^ = nil
}
