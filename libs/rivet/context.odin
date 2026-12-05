package rivet

import "base:runtime"
import "core:log"
import "core:mem/virtual"
import "core:sync"
import "core:thread"
import "core:time"
import "libs:http"
import "libs:rivet/protocol"

Context :: struct {
	actor_id:   string,
	name:       string,
	key:        []string,
	key_text:   Maybe(string),
	generation: u32,
	region:     string,
	namespace:  string,
	fork_chain: []Fork_Link,
	request:    ^http.Request,
	conn:       ^Conn,
	scheduled:  Maybe(Scheduled_Fire),
	instance:   ^Instance,
	dispatch:   ^Dispatch,
	exchange:   ^Exchange,
}

Scheduled_Fire :: struct {
	kind:         Schedule_Kind,
	id:           string,
	name:         string,
	scheduled_at: i64,
	fired_at:     i64,
}

Schedule_Kind :: enum {
	At,
	Cron,
	Every,
}

Ref :: struct {
	envoy:  ^Envoy,
	serial: u64,
}

Timer :: distinct u64

Task_Kind :: enum {
	Keep_Awake,
	Wait_Until,
}

Task :: struct {
	ctx:  Context,
	ref:  Ref,
	kind: Task_Kind,
}

vars_allocator :: proc(ctx: ^Context) -> runtime.Allocator {
	return virtual.arena_allocator(&ctx.instance.vars_arena)
}

aborted :: proc(ctx: ^Context) -> bool {
	if sync.atomic_load(&ctx.instance.abort) {
		return true
	}
	return ctx.dispatch != nil && sync.atomic_load(&ctx.dispatch.aborted)
}

ref :: proc(ctx: ^Context) -> Ref {
	return {envoy = ctx.instance.envoy, serial = ctx.instance.serial}
}

post :: proc(target: Ref, task: proc(ctx: ^Context, vars: ^$Vars, data: $Data), data: Data) -> bool {
	Closure :: struct {
		task: proc(ctx: ^Context, vars: ^Vars, data: Data),
		data: Data,
	}
	invoke :: proc(ctx: ^Context, vars: rawptr, closure: rawptr) {
		typed := (^Closure)(closure)
		typed.task(ctx, (^Vars)(vars), typed.data)
	}
	release :: proc(closure: rawptr) {
		free(closure, runtime.heap_allocator())
	}
	closure := new_clone(Closure{task = task, data = data}, runtime.heap_allocator())
	return post_closure(target, {vars_type = typeid_of(Vars), invoke = invoke, release = release, closure = closure})
}

after :: proc(ctx: ^Context, delay: time.Duration, task: proc(ctx: ^Context, vars: ^$Vars, data: $Data), data: Data) -> Timer {
	Closure :: struct {
		task: proc(ctx: ^Context, vars: ^Vars, data: Data),
		data: Data,
	}
	invoke :: proc(ctx: ^Context, vars: rawptr, closure: rawptr) {
		typed := (^Closure)(closure)
		typed.task(ctx, (^Vars)(vars), typed.data)
	}
	release :: proc(closure: rawptr) {
		free(closure, runtime.heap_allocator())
	}
	assert(typeid_of(Vars) == ctx.instance.definition.vars_type, "rivet: timer vars type does not match the actor")
	closure := new_clone(Closure{task = task, data = data}, runtime.heap_allocator())
	instance := ctx.instance
	envoy := instance.envoy
	sync.mutex_lock(&envoy.mutex)
	defer sync.mutex_unlock(&envoy.mutex)
	instance.next_timer += 1
	id := Timer(instance.next_timer)
	append(&instance.timers, Timer_Entry{id = id, due_ms = now_ms() + i64(time.duration_milliseconds(delay)), call = {vars_type = typeid_of(Vars), invoke = invoke, release = release, closure = closure}})
	wake(envoy)
	return id
}

cancel_timer :: proc(ctx: ^Context, timer: Timer) -> bool {
	instance := ctx.instance
	sync.mutex_lock(&instance.envoy.mutex)
	defer sync.mutex_unlock(&instance.envoy.mutex)
	for entry, index in instance.timers {
		if entry.id == timer {
			entry.call.release(entry.call.closure)
			unordered_remove(&instance.timers, index)
			return true
		}
	}
	return false
}

spawn :: proc(ctx: ^Context, task: proc(task: ^Task, data: $Data), data: Data, kind := Task_Kind.Keep_Awake) -> bool {
	Closure :: struct {
		task: proc(task: ^Task, data: Data),
		data: Data,
	}
	invoke :: proc(task: ^Task, closure: rawptr) {
		typed := (^Closure)(closure)
		typed.task(task, typed.data)
	}
	instance := ctx.instance
	if !begin_task(instance, kind) {
		return false
	}
	closure := new_clone(Closure{task = task, data = data}, runtime.heap_allocator())
	start_task_thread(instance, kind, invoke, closure)
	return true
}

task_aborted :: proc(task: ^Task) -> bool {
	return sync.atomic_load(&task.ctx.instance.abort)
}

task_wait :: proc(task: ^Task, duration: time.Duration) -> (completed: bool) {
	instance := task.ctx.instance
	deadline := time.time_add(time.now(), duration)
	sync.mutex_lock(&instance.abort_mutex)
	defer sync.mutex_unlock(&instance.abort_mutex)
	for !sync.atomic_load(&instance.abort) {
		remaining := time.diff(time.now(), deadline)
		if remaining <= 0 {
			return true
		}
		sync.cond_wait_with_timeout(&instance.abort_cond, &instance.abort_mutex, remaining)
	}
	return false
}

sleep :: proc(ctx: ^Context) {
	instance := ctx.instance
	envoy := instance.envoy
	sync.mutex_lock(&envoy.mutex)
	defer sync.mutex_unlock(&envoy.mutex)
	if instance.phase != .Running || instance.sleep_requested {
		return
	}
	instance.sleep_requested = true
	queue_event_locked(instance, protocol.Event_Actor_Intent{intent = protocol.Actor_Intent_Sleep{}})
	wake(envoy)
}

destroy_actor :: proc(ctx: ^Context) {
	instance := ctx.instance
	envoy := instance.envoy
	sync.mutex_lock(&envoy.mutex)
	defer sync.mutex_unlock(&envoy.mutex)
	if instance.phase > .Grace || instance.destroy_requested {
		return
	}
	instance.destroy_requested = true
	queue_event_locked(instance, protocol.Event_Actor_Intent{intent = protocol.Actor_Intent_Stop{}})
	wake(envoy)
}

actor_client :: proc(ctx: ^Context) -> Client {
	config := ctx.instance.envoy.config
	return {endpoint = config.endpoint, token = config.token, namespace = config.namespace, pool = config.pool, encoding = .Bare, timeout_ms = DEFAULT_CLIENT_TIMEOUT_MS}
}

@(private)
Closure_Call :: struct {
	vars_type: typeid,
	invoke:    proc(ctx: ^Context, vars: rawptr, closure: rawptr),
	release:   proc(closure: rawptr),
	closure:   rawptr,
}

@(private)
Timer_Entry :: struct {
	id:     Timer,
	due_ms: i64,
	call:   Closure_Call,
}

@(private)
post_closure :: proc(target: Ref, call: Closure_Call) -> bool {
	envoy := target.envoy
	sync.mutex_lock(&envoy.mutex)
	instance, found := envoy.live[target.serial]
	accepted := found && instance.phase <= .Grace && instance.definition.vars_type == call.vars_type
	if accepted {
		push_job(instance, Closure_Job{call = call})
	}
	sync.mutex_unlock(&envoy.mutex)
	if !accepted {
		if found && instance.definition.vars_type != call.vars_type {
			log.errorf("rivet: post to %s used the wrong vars type", instance.ctx.name)
		}
		call.release(call.closure)
	}
	return accepted
}

@(private)
begin_task :: proc(instance: ^Instance, kind: Task_Kind) -> bool {
	sync.mutex_lock(&instance.envoy.mutex)
	defer sync.mutex_unlock(&instance.envoy.mutex)
	if instance.phase > .Grace {
		return false
	}
	instance.tasks += 1
	switch kind {
	case .Keep_Awake:
		instance.keep_awake += 1
	case .Wait_Until:
		instance.wait_until += 1
	}
	return true
}

@(private)
end_task :: proc(instance: ^Instance, kind: Task_Kind) {
	envoy := instance.envoy
	sync.mutex_lock(&envoy.mutex)
	instance.tasks -= 1
	switch kind {
	case .Keep_Awake:
		instance.keep_awake -= 1
	case .Wait_Until:
		instance.wait_until -= 1
	}
	sync.atomic_store(&instance.last_active_ms, now_ms())
	sync.mutex_unlock(&envoy.mutex)
	wake(envoy)
}

@(private)
Task_Start :: struct {
	instance: ^Instance,
	kind:     Task_Kind,
	invoke:   proc(task: ^Task, closure: rawptr),
	closure:  rawptr,
	logger:   log.Logger,
}

@(private)
start_task_thread :: proc(instance: ^Instance, kind: Task_Kind, invoke: proc(task: ^Task, closure: rawptr), closure: rawptr) {
	start := new_clone(Task_Start{instance = instance, kind = kind, invoke = invoke, closure = closure, logger = context.logger}, runtime.heap_allocator())
	spawn_task(start, proc(worker: ^thread.Thread) {
		start := (^Task_Start)(worker.data)
		context.logger = start.logger
		task := Task {
			ctx  = start.instance.ctx,
			ref  = {envoy = start.instance.envoy, serial = start.instance.serial},
			kind = start.kind,
		}
		start.invoke(&task, start.closure)
		free(start.closure, runtime.heap_allocator())
		end_task(start.instance, start.kind)
		free(start, runtime.heap_allocator())
		free_all(context.temp_allocator)
	})
}

@(private)
spawn_task :: proc(start: ^Task_Start, body: proc(worker: ^thread.Thread)) {
	context.allocator = runtime.heap_allocator()
	worker := thread.create(body)
	worker.data = start
	thread.start(worker)
	sync.mutex_lock(&detached.mutex)
	defer sync.mutex_unlock(&detached.mutex)
	kept := 0
	for finished in detached.threads {
		if thread.is_done(finished) {
			thread.join(finished)
			thread.destroy(finished)
		} else {
			detached.threads[kept] = finished
			kept += 1
		}
	}
	resize(&detached.threads, kept)
	append(&detached.threads, worker)
}

@(private)
detached: struct {
	mutex:   sync.Mutex,
	threads: [dynamic]^thread.Thread,
}

@(private)
start_run_handler :: proc(instance: ^Instance) {
	run := instance.definition.hooks.run
	if run == nil {
		return
	}
	sync.mutex_lock(&instance.envoy.mutex)
	if instance.run_active {
		sync.mutex_unlock(&instance.envoy.mutex)
		return
	}
	instance.tasks += 1
	instance.run_active = true
	sync.mutex_unlock(&instance.envoy.mutex)
	invoke :: proc(task: ^Task, closure: rawptr) {
		instance := task.ctx.instance
		instance.definition.hooks.run(task)
		envoy := instance.envoy
		sync.mutex_lock(&envoy.mutex)
		instance.run_active = false
		sync.mutex_unlock(&envoy.mutex)
	}
	start := new_clone(Task_Start{instance = instance, kind = .Wait_Until, invoke = invoke, closure = nil, logger = context.logger}, runtime.heap_allocator())
	spawn_task(start, proc(worker: ^thread.Thread) {
		start := (^Task_Start)(worker.data)
		context.logger = start.logger
		instance := start.instance
		task := Task {
			ctx  = instance.ctx,
			ref  = {envoy = instance.envoy, serial = instance.serial},
			kind = .Wait_Until,
		}
		start.invoke(&task, nil)
		envoy := instance.envoy
		sync.mutex_lock(&envoy.mutex)
		instance.tasks -= 1
		sync.atomic_store(&instance.last_active_ms, now_ms())
		sync.mutex_unlock(&envoy.mutex)
		wake(envoy)
		free(start, runtime.heap_allocator())
		free_all(context.temp_allocator)
	})
}

@(private)
signal_abort :: proc(instance: ^Instance) {
	sync.mutex_lock(&instance.abort_mutex)
	sync.atomic_store(&instance.abort, true)
	sync.cond_broadcast(&instance.abort_cond)
	sync.mutex_unlock(&instance.abort_mutex)
}
