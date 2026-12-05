package rivet

import "base:runtime"
import "core:container/queue"
import "core:encoding/uuid"
import "core:fmt"
import "core:log"
import "core:math/rand"
import "core:mem/virtual"
import "core:net"
import "core:os"
import "core:strconv"
import "core:strings"
import "core:sync"
import "core:sys/posix"
import "core:thread"
import "core:time"
import "libs:bare"
import "libs:http"
import "libs:rivet/protocol"
import "libs:websocket"

REQUEST_TIMEOUT :: 30 * time.Second
MAX_POLL_MS :: 1000
BODY_WINDOW_STEP :: 256 * 1024
RESPONSE_WINDOW :: 1024 * 1024
STREAM_CHUNK :: 64 * 1024
DEFAULT_WORKERS :: 16

Config :: struct {
	endpoint:  string,
	token:     string,
	namespace: string,
	pool:      string,
	region:    string,
	version:   u32,
	workers:   int,
}

config_from_env :: proc(allocator := context.allocator) -> (config: Config, ok: bool) {
	client := client_from_env(allocator) or_return
	config = {
		endpoint  = client.endpoint,
		token     = client.token,
		namespace = client.namespace,
		pool      = client.pool,
		region    = os.get_env("RIVET_REGION", allocator),
		version   = 1,
		workers   = DEFAULT_WORKERS,
	}
	if text := os.get_env("RIVET_NODE_VERSION", context.temp_allocator); text != "" {
		if version, parsed := strconv.parse_u64(text); parsed {
			config.version = u32(version)
		}
	}
	return config, true
}

serve :: proc(registry: ^Registry, config: Config) -> Error {
	heap := runtime.heap_allocator()
	envoy := new(Envoy, heap)
	defer free(envoy, heap)
	envoy.registry = registry
	envoy.config = config
	envoy.key = new_envoy_key()
	envoy.metadata = {envoy_lost_threshold = 40_000, actor_stop_threshold = 30_000}
	envoy.instances = make(map[string]^Instance, heap)
	envoy.live = make(map[u64]^Instance, heap)
	envoy.pending = make(map[u32]^Pending, heap)
	envoy.sockets = make(map[Tunnel_Key]u64, heap)
	envoy.requests = make(map[Tunnel_Key]^Tunnel_Request, heap)
	envoy.streams = make(map[Tunnel_Key]^Response_Stream, heap)
	envoy.outbox = make([dynamic][]byte, 0, 16, heap)
	envoy.retired = make([dynamic]^Instance, heap)
	envoy.workers.threads = make([dynamic]^thread.Thread, heap)
	defer {
		delete(envoy.instances)
		delete(envoy.live)
		delete(envoy.pending)
		delete(envoy.sockets)
		delete(envoy.requests)
		delete(envoy.streams)
		delete(envoy.outbox)
		delete(envoy.retired)
	}
	if posix.pipe(&envoy.wake) != .OK {
		return .Failed
	}
	posix.fcntl(envoy.wake[0], .SETFL, posix.O_NONBLOCK)
	posix.fcntl(envoy.wake[1], .SETFL, posix.O_NONBLOCK)

	active_envoy = envoy
	posix.signal(.SIGTERM, on_terminate)
	posix.signal(.SIGINT, on_terminate)

	workers_start(envoy, max(config.workers, 1))
	attempt := 0
	for !sync.atomic_load(&envoy.finished) {
		if envoy.last_contact_ms > 0 && now_ms() - envoy.last_contact_ms > envoy.metadata.envoy_lost_threshold {
			lose_instances(envoy)
			delete(envoy.key)
			envoy.key = new_envoy_key()
		}
		conn, dial_err := websocket.dial(connect_url(envoy, context.temp_allocator), {protocols = connect_protocols(envoy, context.temp_allocator)})
		if dial_err != nil {
			log.warnf("rivet: connect failed: %v", dial_err)
			backoff(&attempt, 0)
			continue
		}
		connected_at := now_ms()
		retry_after := run_session(envoy, conn)
		websocket.destroy(conn)
		drop_session(envoy)
		free_all(context.temp_allocator)
		if envoy.terminal || sync.atomic_load(&envoy.finished) {
			break
		}
		if now_ms() - connected_at > 60_000 {
			attempt = 0
		}
		backoff(&attempt, retry_after)
	}
	workers_stop(envoy)
	if envoy.terminal {
		return .Failed
	}
	return nil
}

@(private)
Phase :: enum {
	Starting,
	Running,
	Grace,
	Finalizing,
	Stopped,
}

@(private)
Stop_Kind :: enum {
	Sleep,
	Destroy,
}

@(private)
Envoy :: struct {
	registry:        ^Registry,
	config:          Config,
	key:             string,
	wake:            [2]posix.FD,
	mutex:           sync.Mutex,
	outbox:          [dynamic][]byte,
	instances:       map[string]^Instance,
	live:            map[u64]^Instance,
	retired:         [dynamic]^Instance,
	next_serial:     u64,
	pending:         map[u32]^Pending,
	next_request_id: u32,
	sockets:         map[Tunnel_Key]u64,
	requests:        map[Tunnel_Key]^Tunnel_Request,
	streams:         map[Tunnel_Key]^Response_Stream,
	metadata:        protocol.Protocol_Metadata,
	last_contact_ms: i64,
	workers:         Workers,
	draining:        bool,
	finished:        bool,
	stopping_sent:   bool,
	drain_deadline:  i64,
	terminal:        bool,
}

@(private)
Pending_Fork :: struct {
	fork_id:   []byte,
	actor_id:  string,
	key:       []string,
	forked_at: i64,
	input:     []byte,
}

@(private)
Instance :: struct {
	envoy:             ^Envoy,
	definition:        ^Actor_Definition,
	serial:            u64,
	arena:             virtual.Arena,
	vars_arena:        virtual.Arena,
	vars:              rawptr,
	ctx:               Context,
	input:             []byte,
	pending_fork:      Maybe(Pending_Fork),
	phase:             Phase,
	stop_kind:         Stop_Kind,
	stop_received:     bool,
	mailbox_mutex:     sync.Mutex,
	mailbox:           queue.Queue(Job),
	scheduled:         bool,
	mailbox_thread:    int,
	event_index:       i64,
	unacked:           [dynamic]Pending_Event,
	sleep_requested:   bool,
	destroy_requested: bool,
	last_active_ms:    i64,
	idle_since_ms:     i64,
	timers:            [dynamic]Timer_Entry,
	next_timer:        u64,
	tasks:             int,
	keep_awake:        int,
	wait_until:        int,
	run_active:        bool,
	abort:             bool,
	abort_mutex:       sync.Mutex,
	abort_cond:        sync.Cond,
	conns:             [dynamic]^Conn,
	conn_count:        int,
	http_active:       int,
	db_mutex:          sync.Recursive_Mutex,
	transaction_depth: int,
	dispatch:          ^Dispatch,
	alarm_at:          i64,
	alarm_posted:      bool,
	last_pushed_alarm: Maybe(i64),
	alarm_dirty:       bool,
	alarm_ever_pushed: bool,
	run_wake_at:       i64,
	history_inserts:   int,
	grace_deadline_ms: i64,
	finalize_posted:   bool,
	inspector_token:   string,
}

@(private)
Dispatch :: struct {
	deadline_ms: i64,
	timeout_ms:  int,
	hook:        string,
	reply:       Dispatch_Reply,
	aborted:     bool,
	claimed:     bool,
}

@(private)
Http_Reply :: struct {
	key:      Tunnel_Key,
	encoding: Encoding,
}

@(private)
Conn_Action_Reply :: struct {
	key:       Tunnel_Key,
	encoding:  Encoding,
	action_id: u64,
}

@(private)
Conn_Reject_Reply :: struct {
	key:      Tunnel_Key,
	encoding: Encoding,
}

@(private)
Lifecycle_Reply :: struct {}

@(private)
Dispatch_Reply :: union {
	Http_Reply,
	Conn_Action_Reply,
	Conn_Reject_Reply,
	Lifecycle_Reply,
}

@(private)
Pending_Event :: struct {
	index: i64,
	frame: []byte,
}

@(private)
Pending :: struct {
	done:  sync.Sema,
	frame: []byte,
}

@(private)
Tunnel_Key :: struct {
	gateway_id: protocol.Gateway_Id,
	request_id: protocol.Request_Id,
}

@(private)
Tunnel_Request :: struct {
	key:          Tunnel_Key,
	serial:       u64,
	arena:        virtual.Arena,
	request:      http.Request,
	body:         [dynamic]byte,
	consumed:     u64,
	acknowledged: u64,
	dispatched:   bool,
	aborted:      bool,
}

@(private)
Response_Stream :: struct {
	key:      Tunnel_Key,
	sent:     u64,
	consumed: u64,
	aborted:  bool,
	cond:     sync.Cond,
}

@(private)
Job :: union {
	Start_Job,
	Stop_Job,
	Finalize_Job,
	^Tunnel_Request,
	Socket_Open_Job,
	Socket_Message_Job,
	Socket_Close_Job,
	Alarm_Job,
	Closure_Job,
}

@(private)
Start_Job :: struct {
	fresh: bool,
}

@(private)
Stop_Job :: struct {
	kind: Stop_Kind,
}

@(private)
Finalize_Job :: struct {
	deadline_reached: bool,
}

@(private)
Socket_Open_Job :: struct {
	conn: ^Conn,
}

@(private)
Socket_Message_Job :: struct {
	key:    Tunnel_Key,
	data:   []byte,
	binary: bool,
}

@(private)
Socket_Close_Job :: struct {
	key:    Tunnel_Key,
	code:   u16,
	reason: string,
}

@(private)
Alarm_Job :: struct {}

@(private)
Closure_Job :: struct {
	call: Closure_Call,
}

@(private)
Workers :: struct {
	mutex:   sync.Mutex,
	cond:    sync.Cond,
	ready:   queue.Queue(^Instance),
	threads: [dynamic]^thread.Thread,
	stopped: bool,
}

@(private)
active_envoy: ^Envoy

@(private)
on_terminate :: proc "c" (signal: posix.Signal) {
	envoy := active_envoy
	if envoy == nil {
		return
	}
	sync.atomic_store(&envoy.draining, true)
	byte_value := u8(1)
	posix.write(envoy.wake[1], &byte_value, 1)
}

@(private)
now_ms :: proc() -> i64 {
	return time.to_unix_nanoseconds(time.now()) / 1_000_000
}

@(private)
new_envoy_key :: proc() -> string {
	return uuid.to_string_allocated(uuid.generate_v4(), runtime.heap_allocator())
}

@(private)
connect_url :: proc(envoy: ^Envoy, allocator := context.allocator) -> string {
	endpoint := envoy.config.endpoint
	switch {
	case strings.has_prefix(endpoint, "https://"):
		endpoint = strings.concatenate({"wss://", endpoint[len("https://"):]}, context.temp_allocator)
	case strings.has_prefix(endpoint, "http://"):
		endpoint = strings.concatenate({"ws://", endpoint[len("http://"):]}, context.temp_allocator)
	}
	return fmt.aprintf(
		"%s/envoys/connect?protocol_version=%d&namespace=%s&envoy_key=%s&version=%d&pool_name=%s",
		strings.trim_right(endpoint, "/"),
		protocol.VERSION,
		net.percent_encode(envoy.config.namespace, context.temp_allocator),
		net.percent_encode(envoy.key, context.temp_allocator),
		envoy.config.version,
		net.percent_encode(envoy.config.pool, context.temp_allocator),
		allocator = allocator,
	)
}

@(private)
connect_protocols :: proc(envoy: ^Envoy, allocator := context.allocator) -> []string {
	if envoy.config.token == "" {
		return slice_of_strings({"rivet"}, allocator)
	}
	return slice_of_strings({"rivet", fmt.aprintf("rivet_token.%s", envoy.config.token, allocator = allocator)}, allocator)
}

@(private)
slice_of_strings :: proc(values: []string, allocator := context.allocator) -> []string {
	result := make([]string, len(values), allocator)
	copy(result, values)
	return result
}

@(private)
backoff :: proc(attempt: ^int, retry_after_ms: int) {
	delay: int
	if retry_after_ms > 0 {
		hint := clamp(retry_after_ms, 100, 5_000)
		delay = hint + rand.int_max(hint)
	} else {
		delay = rand.int_max(min(1_000 << uint(min(attempt^, 3)), 4_000) + 1)
	}
	attempt^ += 1
	time.sleep(time.Duration(delay) * time.Millisecond)
}

@(private)
run_session :: proc(envoy: ^Envoy, conn: ^websocket.Conn) -> (retry_after_ms: int) {
	if !write_message(conn, metadata_message(envoy)) {
		return 0
	}
	frame_arena: virtual.Arena
	if virtual.arena_init_growing(&frame_arena) != nil {
		return 0
	}
	defer virtual.arena_destroy(&frame_arena)

	timeout_ms := 0
	for {
		descriptors := [2]posix.pollfd{{fd = conn.socket, events = {.IN}}, {fd = envoy.wake[0], events = {.IN}}}
		posix.poll(raw_data(descriptors[:]), 2, i32(timeout_ms))
		if .IN in descriptors[1].revents {
			drain_pipe(envoy.wake[0])
		}
		if descriptors[0].revents != {} {
			if websocket.fill(conn) != nil {
				log.warn("rivet: connection lost")
				return 0
			}
		}
		for {
			message, found, err := websocket.next(conn)
			if err != nil {
				log.warnf("rivet: protocol error: %v", err)
				return 0
			}
			if !found {
				break
			}
			#partial switch message.opcode {
			case .Binary:
				virtual.arena_free_all(&frame_arena)
				handle_frame(envoy, conn, message.data, virtual.arena_allocator(&frame_arena))
			case .Close:
				code, reason := websocket.close_code(message)
				log.warnf("rivet: engine closed connection %d %s", code, reason)
				return close_retry_after(envoy, reason)
			}
		}
		next_ms := run_timers(envoy)
		if !flush_outbox(envoy, conn) {
			return 0
		}
		free_all(context.temp_allocator)
		if sync.atomic_load(&envoy.finished) {
			websocket.write(conn, .Close, {0x03, 0xE8})
			return 0
		}
		timeout_ms = int(clamp(next_ms - now_ms(), 0, MAX_POLL_MS))
	}
}

@(private)
close_retry_after :: proc(envoy: ^Envoy, reason: string) -> int {
	code, _, rest := strings.partition(reason, ";")
	code, _, _ = strings.partition(code, "#")
	if code == "pool.not_found" || code == "ws.eviction" {
		envoy.terminal = true
		return 0
	}
	if strings.has_prefix(rest, "retry_after_ms=") {
		value, _, _ := strings.partition(rest[len("retry_after_ms="):], "#")
		if parsed, ok := strconv.parse_int(value); ok {
			return parsed
		}
	}
	return 0
}

@(private)
drain_pipe :: proc(fd: posix.FD) {
	buffer: [64]byte
	for posix.read(fd, raw_data(buffer[:]), len(buffer)) > 0 {
	}
}

@(private)
write_message :: proc(conn: ^websocket.Conn, message: protocol.To_Rivet) -> bool {
	frame, err := bare.marshal(message, context.temp_allocator)
	if err != nil {
		log.errorf("rivet: encode failed: %v", err)
		return true
	}
	return websocket.write(conn, .Binary, frame) == nil
}

@(private)
metadata_message :: proc(envoy: ^Envoy) -> protocol.To_Rivet {
	names := make(map[string]protocol.Actor_Name, context.temp_allocator)
	for name, definition in envoy.registry.definitions {
		builder := strings.builder_make(context.temp_allocator)
		strings.write_byte(&builder, '{')
		first := true
		if definition.options.icon != "" {
			strings.write_string(&builder, `"icon":`)
			write_json_string(&builder, definition.options.icon)
			first = false
		}
		if definition.options.display_name != "" {
			if !first {
				strings.write_byte(&builder, ',')
			}
			strings.write_string(&builder, `"name":`)
			write_json_string(&builder, definition.options.display_name)
		}
		strings.write_byte(&builder, '}')
		names[name] = {metadata = strings.to_string(builder)}
	}
	return protocol.To_Rivet_Metadata{prepopulate_actor_names = names, metadata = `{"rivetkit":{"version":"3.1.1"}}`}
}

@(private)
flush_outbox :: proc(envoy: ^Envoy, conn: ^websocket.Conn) -> bool {
	sync.mutex_lock(&envoy.mutex)
	frames := envoy.outbox
	envoy.outbox = make([dynamic][]byte, 0, 16, runtime.heap_allocator())
	sync.mutex_unlock(&envoy.mutex)
	defer delete(frames)
	for frame, index in frames {
		if websocket.write(conn, .Binary, frame) != nil {
			for remaining in frames[index:] {
				delete(remaining, runtime.heap_allocator())
			}
			return false
		}
		delete(frame, runtime.heap_allocator())
	}
	return true
}

@(private)
enqueue :: proc(envoy: ^Envoy, message: protocol.To_Rivet) {
	sync.mutex_lock(&envoy.mutex)
	enqueue_locked(envoy, message)
	sync.mutex_unlock(&envoy.mutex)
	wake(envoy)
}

@(private)
enqueue_locked :: proc(envoy: ^Envoy, message: protocol.To_Rivet) {
	frame, err := bare.marshal(message, runtime.heap_allocator())
	if err != nil {
		log.errorf("rivet: encode failed: %v", err)
		return
	}
	append(&envoy.outbox, frame)
}

@(private)
wake :: proc(envoy: ^Envoy) {
	byte_value := u8(1)
	posix.write(envoy.wake[1], &byte_value, 1)
}

@(private)
drop_session :: proc(envoy: ^Envoy) {
	sync.mutex_lock(&envoy.mutex)
	defer sync.mutex_unlock(&envoy.mutex)
	for _, pending in envoy.pending {
		pending.frame = nil
		sync.sema_post(&pending.done)
	}
	clear(&envoy.pending)
	for frame in envoy.outbox {
		delete(frame, runtime.heap_allocator())
	}
	clear(&envoy.outbox)
	envoy.stopping_sent = false
	for _, request in envoy.requests {
		if request.dispatched {
			request.aborted = true
			continue
		}
		if instance, found := envoy.live[request.serial]; found {
			sync.atomic_sub(&instance.http_active, 1)
		}
		free_request(request)
	}
	clear(&envoy.requests)
	for _, stream in envoy.streams {
		stream.aborted = true
		sync.cond_broadcast(&stream.cond)
	}
	clear(&envoy.streams)
	for key, serial in envoy.sockets {
		if instance, found := envoy.live[serial]; found {
			push_job(instance, Socket_Close_Job{key = key, code = 1001, reason = strings.clone("gateway disconnected", runtime.heap_allocator())})
		}
	}
	clear(&envoy.sockets)
}

@(private)
lose_instances :: proc(envoy: ^Envoy) {
	sync.mutex_lock(&envoy.mutex)
	defer sync.mutex_unlock(&envoy.mutex)
	for _, instance in envoy.instances {
		instance.phase = .Stopped
		signal_abort(instance)
		clear_unacked(instance)
		append(&envoy.retired, instance)
	}
	clear(&envoy.instances)
	for instance in envoy.retired {
		clear_unacked(instance)
	}
}

@(private)
clear_unacked :: proc(instance: ^Instance) {
	for event in instance.unacked {
		delete(event.frame, runtime.heap_allocator())
	}
	clear(&instance.unacked)
}

@(private)
handle_frame :: proc(envoy: ^Envoy, conn: ^websocket.Conn, data: []byte, allocator: runtime.Allocator) {
	context.allocator = allocator
	message: protocol.To_Envoy
	if err := bare.unmarshal(data, &message, allocator); err != nil {
		log.errorf("rivet: decode failed: %v", err)
		return
	}
	switch value in message {
	case protocol.To_Envoy_Ping:
		envoy.last_contact_ms = now_ms()
		write_message(conn, protocol.To_Rivet_Pong{ts = value.ts})
	case protocol.To_Envoy_Init:
		envoy.metadata = value.metadata
		envoy.last_contact_ms = now_ms()
		log.infof("rivet: connected to %s as %s", envoy.config.endpoint, envoy.key)
		resend_unacked(envoy)
	case protocol.To_Envoy_Commands:
		for command in value {
			handle_command(envoy, command)
		}
	case protocol.To_Envoy_Ack_Events:
		acknowledge(envoy, value.last_event_checkpoints)
	case protocol.To_Envoy_Kv_Response:
		complete(envoy, value.request_id, data)
	case protocol.To_Envoy_Sqlite_Exec_Response:
		complete(envoy, value.request_id, data)
	case protocol.To_Envoy_Sqlite_Execute_Response:
		complete(envoy, value.request_id, data)
	case protocol.To_Envoy_Sqlite_Execute_Batch_Response:
		complete(envoy, value.request_id, data)
	case protocol.To_Envoy_Tunnel_Message:
		handle_tunnel(envoy, value)
	case protocol.To_Envoy_Sqlite_Get_Pages_Response,
	     protocol.To_Envoy_Sqlite_Commit_Response,
	     protocol.To_Envoy_Sqlite_Commit_Stage_Begin_Response,
	     protocol.To_Envoy_Sqlite_Commit_Stage_Segment_Response,
	     protocol.To_Envoy_Sqlite_Commit_Finalize_Response,
	     protocol.To_Envoy_Sqlite_Prove_Tail:
	}
}

@(private)
resend_unacked :: proc(envoy: ^Envoy) {
	sync.mutex_lock(&envoy.mutex)
	defer sync.mutex_unlock(&envoy.mutex)
	if sync.atomic_load(&envoy.draining) {
		envoy.stopping_sent = false
	}
	for _, instance in envoy.live {
		for event in instance.unacked {
			append(&envoy.outbox, slice_clone(event.frame, runtime.heap_allocator()))
		}
	}
}

@(private)
acknowledge :: proc(envoy: ^Envoy, checkpoints: []protocol.Actor_Checkpoint) {
	sync.mutex_lock(&envoy.mutex)
	defer sync.mutex_unlock(&envoy.mutex)
	for checkpoint in checkpoints {
		for _, instance in envoy.live {
			if instance.ctx.actor_id != checkpoint.actor_id || instance.ctx.generation != checkpoint.generation {
				continue
			}
			kept := 0
			for event in instance.unacked {
				if event.index <= checkpoint.index {
					delete(event.frame, runtime.heap_allocator())
				} else {
					instance.unacked[kept] = event
					kept += 1
				}
			}
			resize(&instance.unacked, kept)
		}
	}
}

@(private)
complete :: proc(envoy: ^Envoy, request_id: u32, data: []byte) {
	sync.mutex_lock(&envoy.mutex)
	defer sync.mutex_unlock(&envoy.mutex)
	pending, ok := envoy.pending[request_id]
	if !ok {
		return
	}
	delete_key(&envoy.pending, request_id)
	pending.frame = slice_clone(data, runtime.heap_allocator())
	sync.sema_post(&pending.done)
}

@(private)
round_trip :: proc(envoy: ^Envoy, message: ^protocol.To_Rivet, request_id: ^u32) -> (response: protocol.To_Envoy, err: Error) {
	heap := runtime.heap_allocator()
	pending := new(Pending, heap)
	defer free(pending, heap)
	sync.mutex_lock(&envoy.mutex)
	id := envoy.next_request_id
	envoy.next_request_id += 1
	envoy.pending[id] = pending
	request_id^ = id
	enqueue_locked(envoy, message^)
	sync.mutex_unlock(&envoy.mutex)
	wake(envoy)

	if !sync.sema_wait_with_timeout(&pending.done, REQUEST_TIMEOUT) {
		sync.mutex_lock(&envoy.mutex)
		_, waiting := envoy.pending[id]
		if waiting {
			delete_key(&envoy.pending, id)
		}
		sync.mutex_unlock(&envoy.mutex)
		if waiting {
			return {}, .Timed_Out
		}
		sync.sema_wait(&pending.done)
	}
	if pending.frame == nil {
		return {}, .Disconnected
	}
	defer delete(pending.frame, heap)
	if bare.unmarshal(pending.frame, &response) != nil {
		return {}, .Decode_Failed
	}
	return response, nil
}

@(private)
find_instance :: proc(envoy: ^Envoy, actor_id: string, generation: Maybe(u32)) -> ^Instance {
	instance, ok := envoy.instances[actor_id]
	if !ok {
		return nil
	}
	if expected, has := generation.?; has && expected != instance.ctx.generation {
		return nil
	}
	return instance
}

@(private)
handle_command :: proc(envoy: ^Envoy, command: protocol.Command_Wrapper) {
	checkpoint := command.checkpoint
	switch value in command.inner {
	case protocol.Command_Start_Actor:
		definition, known := envoy.registry.definitions[value.config.name]
		if !known {
			log.errorf("rivet: unknown actor %s", value.config.name)
			send_orphan_stopped(envoy, checkpoint, .Error, "unknown actor")
			return
		}
		sync.mutex_lock(&envoy.mutex)
		defer sync.mutex_unlock(&envoy.mutex)
		if existing, exists := envoy.instances[checkpoint.actor_id]; exists {
			if existing.ctx.generation >= checkpoint.generation {
				return
			}
			existing.phase = .Stopped
			signal_abort(existing)
			delete_key(&envoy.instances, checkpoint.actor_id)
			append(&envoy.retired, existing)
		}
		instance := new_instance(envoy, definition, checkpoint, value)
		envoy.instances[instance.ctx.actor_id] = instance
		envoy.live[instance.serial] = instance
		push_job(instance, Start_Job{fresh = is_fresh(value.preloaded_kv)})
	case protocol.Command_Stop_Actor:
		sync.mutex_lock(&envoy.mutex)
		instance := find_instance(envoy, checkpoint.actor_id, checkpoint.generation)
		if instance == nil {
			sync.mutex_unlock(&envoy.mutex)
			send_orphan_stopped(envoy, checkpoint, .Ok, "")
			return
		}
		if !instance.stop_received {
			instance.stop_received = true
			kind := Stop_Kind.Sleep
			if value.reason == .Stop_Intent || value.reason == .Destroy {
				kind = .Destroy
			}
			push_job(instance, Stop_Job{kind = kind})
		}
		sync.mutex_unlock(&envoy.mutex)
	}
}

@(private)
is_fresh :: proc(preloaded: Maybe(protocol.Preloaded_Kv)) -> bool {
	value, ok := preloaded.?
	if !ok || len(value.entries) > 0 {
		return false
	}
	for prefix in value.requested_prefixes {
		if len(prefix) == 0 {
			return true
		}
	}
	return false
}

@(private)
send_orphan_stopped :: proc(envoy: ^Envoy, checkpoint: protocol.Actor_Checkpoint, code: protocol.Stop_Code, message: string) {
	event := protocol.Event_Wrapper {
		checkpoint = {actor_id = checkpoint.actor_id, generation = checkpoint.generation, index = 0},
		inner = protocol.Event_Actor_State_Update{state = protocol.Actor_State_Stopped{code = code, message = message if message != "" else nil}},
	}
	events := []protocol.Event_Wrapper{event}
	enqueue(envoy, protocol.To_Rivet_Events(events))
}

@(private)
new_instance :: proc(envoy: ^Envoy, definition: ^Actor_Definition, checkpoint: protocol.Actor_Checkpoint, start: protocol.Command_Start_Actor) -> ^Instance {
	heap := runtime.heap_allocator()
	instance := new(Instance, heap)
	instance.envoy = envoy
	instance.definition = definition
	envoy.next_serial += 1
	instance.serial = envoy.next_serial
	_ = virtual.arena_init_growing(&instance.arena)
	allocator := virtual.arena_allocator(&instance.arena)
	key: []string
	key_text: Maybe(string)
	if text, has_key := start.config.key.?; has_key {
		key = parse_slash_key(text, allocator)
		key_text = strings.clone(text, allocator)
	}
	if data, has_input := start.config.input.?; has_input {
		instance.input = slice_clone(data, allocator)
	}
	if fork, forking := start.fork.?; forking {
		pending := Pending_Fork {
			fork_id   = slice_clone(fork.fork_id, allocator),
			actor_id  = strings.clone(fork.actor_id, allocator),
			forked_at = fork.forked_at,
			input     = instance.input,
		}
		if text, has_key := fork.key.?; has_key {
			pending.key = parse_slash_key(text, allocator)
		}
		instance.pending_fork = pending
	}
	instance.ctx = {
		actor_id   = strings.clone(checkpoint.actor_id, allocator),
		name       = strings.clone(start.config.name, allocator),
		key        = key,
		key_text   = key_text,
		generation = checkpoint.generation,
		region     = envoy.config.region,
		namespace  = envoy.config.namespace,
		instance   = instance,
	}
	queue.init(&instance.mailbox, allocator = heap)
	instance.unacked = make([dynamic]Pending_Event, heap)
	instance.timers = make([dynamic]Timer_Entry, heap)
	instance.conns = make([dynamic]^Conn, heap)
	instance.last_active_ms = now_ms()
	return instance
}

@(private)
free_instance :: proc(instance: ^Instance) {
	heap := runtime.heap_allocator()
	clear_unacked(instance)
	delete(instance.unacked)
	for entry in instance.timers {
		entry.call.release(entry.call.closure)
	}
	delete(instance.timers)
	for conn in instance.conns {
		free_conn(conn)
	}
	delete(instance.conns)
	for {
		job, ok := queue.pop_front_safe(&instance.mailbox)
		if !ok {
			break
		}
		discard_job(job)
	}
	queue.destroy(&instance.mailbox)
	if instance.vars != nil {
		virtual.arena_destroy(&instance.vars_arena)
	}
	virtual.arena_destroy(&instance.arena)
	free(instance, heap)
}

@(private)
discard_job :: proc(job: Job) {
	heap := runtime.heap_allocator()
	#partial switch value in job {
	case ^Tunnel_Request:
		free_request(value)
	case Socket_Open_Job:
		free_conn(value.conn)
	case Socket_Message_Job:
		delete(value.data, heap)
	case Socket_Close_Job:
		delete(value.reason, heap)
	case Closure_Job:
		value.call.release(value.call.closure)
	}
}

@(private)
push_job :: proc(instance: ^Instance, job: Job) {
	sync.mutex_lock(&instance.mailbox_mutex)
	queue.push_back(&instance.mailbox, job)
	submit := !instance.scheduled
	instance.scheduled = true
	sync.mutex_unlock(&instance.mailbox_mutex)
	sync.atomic_store(&instance.last_active_ms, now_ms())
	if submit {
		workers_submit(&instance.envoy.workers, instance)
	}
}

@(private)
is_idle :: proc(instance: ^Instance) -> bool {
	sync.mutex_lock(&instance.mailbox_mutex)
	defer sync.mutex_unlock(&instance.mailbox_mutex)
	return !instance.scheduled && queue.len(instance.mailbox) == 0
}

@(private)
on_mailbox :: proc(instance: ^Instance) -> bool {
	return sync.atomic_load(&instance.mailbox_thread) == sync.current_thread_id()
}

@(private)
run_mailbox :: proc(instance: ^Instance) {
	envoy := instance.envoy
	sync.atomic_store(&instance.mailbox_thread, sync.current_thread_id())
	for {
		sync.mutex_lock(&instance.mailbox_mutex)
		job, ok := queue.pop_front_safe(&instance.mailbox)
		if !ok {
			sync.atomic_store(&instance.mailbox_thread, 0)
			instance.scheduled = false
			sync.mutex_unlock(&instance.mailbox_mutex)
			break
		}
		sync.mutex_unlock(&instance.mailbox_mutex)
		run_job(instance, job)
		sync.atomic_store(&instance.last_active_ms, now_ms())
	}
	wake(envoy)
}

@(private)
workers_start :: proc(envoy: ^Envoy, count: int) {
	queue.init(&envoy.workers.ready, allocator = runtime.heap_allocator())
	for _ in 0 ..< count {
		worker := thread.create_and_start_with_poly_data2(envoy, context.logger, proc(envoy: ^Envoy, logger: log.Logger) {
			context.logger = logger
			workers := &envoy.workers
			for {
				sync.mutex_lock(&workers.mutex)
				for queue.len(workers.ready) == 0 && !workers.stopped {
					sync.cond_wait(&workers.cond, &workers.mutex)
				}
				if workers.stopped {
					sync.mutex_unlock(&workers.mutex)
					return
				}
				instance := queue.pop_front(&workers.ready)
				sync.mutex_unlock(&workers.mutex)
				run_mailbox(instance)
				free_all(context.temp_allocator)
			}
		})
		append(&envoy.workers.threads, worker)
	}
}

@(private)
workers_submit :: proc(workers: ^Workers, instance: ^Instance) {
	sync.mutex_lock(&workers.mutex)
	queue.push_back(&workers.ready, instance)
	sync.mutex_unlock(&workers.mutex)
	sync.cond_signal(&workers.cond)
}

@(private)
workers_stop :: proc(envoy: ^Envoy) {
	sync.mutex_lock(&envoy.workers.mutex)
	envoy.workers.stopped = true
	sync.mutex_unlock(&envoy.workers.mutex)
	sync.cond_broadcast(&envoy.workers.cond)
	for worker in envoy.workers.threads {
		thread.join(worker)
		thread.destroy(worker)
	}
	delete(envoy.workers.threads)
	queue.destroy(&envoy.workers.ready)
}

@(private)
can_sleep_locked :: proc(instance: ^Instance) -> bool {
	if instance.sleep_requested || instance.destroy_requested {
		return false
	}
	if instance.keep_awake > 0 || instance.run_active {
		return false
	}
	if sync.atomic_load(&instance.conn_count) > 0 || sync.atomic_load(&instance.http_active) > 0 {
		return false
	}
	return is_idle(instance)
}

@(private)
can_finalize_locked :: proc(instance: ^Instance) -> bool {
	if instance.keep_awake > 0 || instance.wait_until > 0 {
		return false
	}
	if instance.stop_kind == .Sleep && instance.run_active {
		return false
	}
	if sync.atomic_load(&instance.http_active) > 0 {
		return false
	}
	return is_idle(instance)
}

@(private)
request_sleep_locked :: proc(instance: ^Instance) {
	if instance.sleep_requested || instance.destroy_requested {
		return
	}
	instance.sleep_requested = true
	queue_event_locked(instance, protocol.Event_Actor_Intent{intent = protocol.Actor_Intent_Sleep{}})
}

@(private)
run_timers :: proc(envoy: ^Envoy) -> (next_ms: i64) {
	now := now_ms()
	next_ms = now + MAX_POLL_MS
	draining := sync.atomic_load(&envoy.draining)
	sync.mutex_lock(&envoy.mutex)
	defer sync.mutex_unlock(&envoy.mutex)

	if draining && !envoy.stopping_sent {
		envoy.stopping_sent = true
		if envoy.drain_deadline == 0 {
			envoy.drain_deadline = now + envoy.metadata.actor_stop_threshold
			log.info("rivet: draining")
		}
		enqueue_locked(envoy, protocol.To_Rivet_Stopping{})
	}

	for _, instance in envoy.instances {
		if instance.phase == .Stopped {
			continue
		}
		if dispatch := instance.dispatch; dispatch != nil && !sync.atomic_load(&dispatch.claimed) {
			if now >= dispatch.deadline_ms {
				dispatch_timed_out_locked(instance, dispatch)
			} else {
				next_ms = min(next_ms, dispatch.deadline_ms)
			}
		}
		if instance.phase == .Running || instance.phase == .Grace {
			kept := 0
			for entry in instance.timers {
				if entry.due_ms <= now {
					push_job(instance, Closure_Job{call = entry.call})
				} else {
					instance.timers[kept] = entry
					kept += 1
					next_ms = min(next_ms, entry.due_ms)
				}
			}
			resize(&instance.timers, kept)
		}
		#partial switch instance.phase {
		case .Running:
			if instance.alarm_at > 0 && !instance.alarm_posted {
				if now >= instance.alarm_at {
					instance.alarm_posted = true
					push_job(instance, Alarm_Job{})
				} else {
					next_ms = min(next_ms, instance.alarm_at)
				}
			}
			if draining {
				request_sleep_locked(instance)
				continue
			}
			if !can_sleep_locked(instance) {
				instance.idle_since_ms = 0
				continue
			}
			if instance.idle_since_ms == 0 {
				instance.idle_since_ms = now
			}
			deadline := max(instance.idle_since_ms, sync.atomic_load(&instance.last_active_ms)) + i64(instance.definition.options.sleep_timeout_ms)
			if now >= deadline {
				request_sleep_locked(instance)
			} else {
				next_ms = min(next_ms, deadline)
			}
		case .Grace:
			if instance.finalize_posted {
				continue
			}
			deadline_reached := now >= instance.grace_deadline_ms
			if deadline_reached || can_finalize_locked(instance) {
				instance.finalize_posted = true
				push_job(instance, Finalize_Job{deadline_reached = deadline_reached})
			} else {
				next_ms = min(next_ms, instance.grace_deadline_ms)
			}
		}
	}

	kept := 0
	for instance in envoy.retired {
		if instance.tasks == 0 && len(instance.unacked) == 0 && is_idle(instance) {
			delete_key(&envoy.live, instance.serial)
			free_instance(instance)
		} else {
			envoy.retired[kept] = instance
			kept += 1
		}
	}
	resize(&envoy.retired, kept)

	if draining && ((len(envoy.instances) == 0 && len(envoy.retired) == 0) || now > envoy.drain_deadline) {
		sync.atomic_store(&envoy.finished, true)
	}
	return next_ms
}

@(private)
dispatch_timed_out_locked :: proc(instance: ^Instance, dispatch: ^Dispatch) {
	if !claim(dispatch) {
		return
	}
	sync.atomic_store(&dispatch.aborted, true)
	envoy := instance.envoy
	err: Remote_Error
	if dispatch.hook == "" {
		err = {status = 408, group = "actor", code = "action_timed_out", message = "Action timed out"}
	} else {
		err = {
			status  = 500,
			group   = "actor",
			code    = "callback_timed_out",
			message = fmt.aprintf("callback `%s` timed out after %d ms", dispatch.hook, dispatch.timeout_ms, allocator = context.temp_allocator),
		}
	}
	err.actor = actor_specifier(instance)
	switch reply in dispatch.reply {
	case nil:
	case Http_Reply:
		send_error_response_locked(envoy, reply.key, reply.encoding, masked(err))
	case Conn_Action_Reply:
		action_id := reply.action_id
		send_conn_frame_locked(envoy, reply.key, reply.encoding, encode_error_frame(reply.encoding, masked(err), action_id, context.temp_allocator))
	case Conn_Reject_Reply:
		send_tunnel_locked(envoy, reply.key, protocol.To_Rivet_Web_Socket_Open{can_hibernate = false})
		send_conn_frame_locked(envoy, reply.key, reply.encoding, encode_error_frame(reply.encoding, err, nil, context.temp_allocator))
		send_tunnel_locked(envoy, reply.key, protocol.To_Rivet_Web_Socket_Close{code = 1011, reason = "actor.callback_timed_out"})
		delete_key(&envoy.sockets, reply.key)
	case Lifecycle_Reply:
		log.errorf("rivet: %s %s: %s", instance.ctx.name, instance.ctx.actor_id, err.message)
		stop_locked(instance, .Error, err.message)
	}
}

@(private)
actor_specifier :: proc(instance: ^Instance) -> Actor_Specifier {
	specifier := Actor_Specifier {
		actor_id   = instance.ctx.actor_id,
		generation = u64(instance.ctx.generation),
	}
	specifier.key = instance.ctx.key_text
	return specifier
}

@(private)
queue_event_locked :: proc(instance: ^Instance, event: protocol.Event) {
	envoy := instance.envoy
	index := instance.event_index
	instance.event_index += 1
	wrapper := protocol.Event_Wrapper {
		checkpoint = {actor_id = instance.ctx.actor_id, generation = instance.ctx.generation, index = index},
		inner = event,
	}
	events := []protocol.Event_Wrapper{wrapper}
	frame, err := bare.marshal(protocol.To_Rivet(protocol.To_Rivet_Events(events)), runtime.heap_allocator())
	if err != nil {
		log.errorf("rivet: encode event failed: %v", err)
		return
	}
	append(&instance.unacked, Pending_Event{index = index, frame = frame})
	append(&envoy.outbox, slice_clone(frame, runtime.heap_allocator()))
}

@(private)
send_event :: proc(instance: ^Instance, event: protocol.Event) {
	sync.mutex_lock(&instance.envoy.mutex)
	queue_event_locked(instance, event)
	sync.mutex_unlock(&instance.envoy.mutex)
	wake(instance.envoy)
}

@(private)
stop_locked :: proc(instance: ^Instance, code: protocol.Stop_Code, message: string) {
	envoy := instance.envoy
	if instance.phase == .Stopped {
		return
	}
	instance.phase = .Stopped
	signal_abort(instance)
	if current, ok := envoy.instances[instance.ctx.actor_id]; ok && current == instance {
		delete_key(&envoy.instances, instance.ctx.actor_id)
		append(&envoy.retired, instance)
	}
	stopped := protocol.Actor_State_Stopped{code = code}
	if message != "" {
		stopped.message = message[:min(len(message), 1024)]
	}
	queue_event_locked(instance, protocol.Event_Actor_State_Update{state = stopped})
	stale := make([dynamic]Tunnel_Key, context.temp_allocator)
	for key, serial in envoy.sockets {
		if serial == instance.serial {
			append(&stale, key)
		}
	}
	for key in stale {
		delete_key(&envoy.sockets, key)
	}
	wake(envoy)
}
