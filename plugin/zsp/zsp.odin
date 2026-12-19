package plugin_zsp

import "core:os"
import "core:strings"
import "core:time"
import ui "libs:zgx"
import zc "libs:zsp/client"

@(private)
Connection :: struct {
	client:  ^zc.Client,
	url:     string,
	attempt: ^Attempt,
	dropped: [dynamic]^Attempt,
	losing:  rawptr,
}

@(private)
Attempt :: struct {
	conn:   ^Connection,
	socket: ui.Socket,
	live:   bool,
}

@(private)
Tick :: struct {
	timer:  ui.Timer,
	fire:   proc(timer: rawptr),
	handed: rawptr,
}

ADDRESS_VARIABLE :: "ZERON_ZSP_ADDRESS"
CREDENTIAL_VARIABLE :: "ZERON_ZSP_TOKEN"

give :: proc(address, credential: string) -> bool {
	return os.set_env(ADDRESS_VARIABLE, address) == nil && os.set_env(CREDENTIAL_VARIABLE, credential) == nil
}

open_given :: proc(local := false) -> ^zc.Client {
	address := os.get_env(ADDRESS_VARIABLE, context.temp_allocator)
	credential := os.get_env(CREDENTIAL_VARIABLE, context.temp_allocator)
	return open(address, credential, local)
}

open :: proc(address: string, credential: string, local := false) -> ^zc.Client {
	conn := new(Connection)
	conn.url = strings.clone(address) if strings.contains(address, "://") else strings.concatenate({"ws://", address})
	t := zc.Transport {
		data     = conn,
		open     = conn_open,
		send     = conn_send,
		close    = conn_close,
		after    = conn_after,
		cancel   = conn_cancel,
		now      = conn_now,
		released = conn_free,
	}
	conn.client = zc.open_pipe(t, credential, local)
	return conn.client
}

destroy :: proc(c: ^zc.Client) {
	zc.destroy(c)
}

@(private)
conn_free :: proc(data: rawptr) {
	conn := (^Connection)(data)
	if conn.losing != nil {
		conn_cancel(conn, conn.losing)
		conn.losing = nil
	}
	if conn.attempt != nil {
		append(&conn.dropped, conn.attempt)
		conn.attempt = nil
	}
	release_dropped(conn)
	delete(conn.dropped)
	delete(conn.url)
	free(conn)
}

@(private)
release_dropped :: proc(conn: ^Connection) {
	for a in conn.dropped {
		ui.release_socket(a.socket)
		free(a)
	}
	clear(&conn.dropped)
}

@(private)
conn_open :: proc(data: rawptr, _: ^zc.Client) {
	conn := (^Connection)(data)
	release_dropped(conn)
	a := new(Attempt)
	a.conn, a.live = conn, true
	conn.attempt = a
	a.socket = ui.socket(conn.url, {no_reconnect = true, on_open = heard_open, on_message = heard_message, on_close = heard_close, data = a})
}

@(private)
heard_open :: proc(data: rawptr) {
	a := (^Attempt)(data)
	if a.live {
		zc.pipe_opened(a.conn.client)
	}
	free_all(context.temp_allocator)
}

@(private)
heard_message :: proc(message: string, binary: bool, data: rawptr) {
	a := (^Attempt)(data)
	if a.live && binary {
		zc.pipe_received(a.conn.client, transmute([]byte)message)
	}
	free_all(context.temp_allocator)
}

@(private)
heard_close :: proc(_: string, data: rawptr) {
	a := (^Attempt)(data)
	if a.live {
		conn := a.conn
		drop(conn)
		zc.pipe_lost(conn.client)
	}
	free_all(context.temp_allocator)
}

@(private)
drop :: proc(conn: ^Connection) {
	a := conn.attempt
	if a == nil {
		return
	}
	conn.attempt = nil
	a.live = false
	ui.close_socket(a.socket)
	append(&conn.dropped, a)
}

@(private)
conn_send :: proc(data: rawptr, bytes: []byte) {
	conn := (^Connection)(data)
	a := conn.attempt
	if a == nil || !a.live || ui.send(a.socket, string(bytes), binary = true) {
		return
	}
	drop(conn)
	if conn.losing == nil {
		conn.losing = conn_after(conn, 0, proc(x: rawptr) {
			conn := (^Connection)(x)
			conn.losing = nil
			zc.pipe_lost(conn.client)
		}, conn)
	}
}

@(private)
conn_close :: proc(data: rawptr) {
	conn := (^Connection)(data)
	drop(conn)
	if conn.losing != nil {
		conn_cancel(conn, conn.losing)
		conn.losing = nil
	}
}

@(private)
conn_after :: proc(_: rawptr, wait: time.Duration, fire: proc(timer: rawptr), handed: rawptr) -> rawptr {
	t := new(Tick)
	t^ = {fire = fire, handed = handed}
	t.timer = ui.after(f64(wait) / f64(time.Millisecond), proc(t: ^Tick) {
		fire, handed, timer := t.fire, t.handed, t.timer
		free(t)
		fire(handed)
		ui.stop(timer)
		free_all(context.temp_allocator)
	}, t)
	return t
}

@(private)
conn_cancel :: proc(_: rawptr, handle: rawptr) {
	t := (^Tick)(handle)
	ui.stop(t.timer)
	free(t)
}

@(private)
conn_now :: proc(_: rawptr) -> time.Time {
	return {_nsec = i64(ui.now() * 1e6)}
}
