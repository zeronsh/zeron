package http

import "core:net"
import "core:strings"
import "core:sync"
import "core:time"

Stream :: struct {
	socket: net.TCP_Socket,
	mutex:  sync.Mutex,
	broken: bool,
}

respond_stream :: proc(response: ^Response, status: int, content_type: string) -> (stream: ^Stream, ok: bool) {
	if response.stream != nil {
		return nil, false
	}
	response.status = status
	response.headers["content-type"] = content_type
	head := strings.builder_make(context.temp_allocator)
	write_head(&head, response, streaming = true)
	stream = new(Stream)
	stream.socket = response.socket
	response.stream = stream
	return stream, stream_write(stream, head.buf[:])
}

respond_events :: proc(response: ^Response) -> (stream: ^Stream, ok: bool) {
	response.headers["cache-control"] = "no-cache"
	response.headers["x-accel-buffering"] = "no"
	return respond_stream(response, 200, "text/event-stream")
}

stream_write :: proc(stream: ^Stream, data: []byte) -> bool {
	sync.mutex_lock(&stream.mutex)
	defer sync.mutex_unlock(&stream.mutex)
	if stream.broken {
		return false
	}
	remaining := data
	for len(remaining) > 0 {
		sent, err := net.send_tcp(stream.socket, remaining)
		if err != nil {
			stream.broken = true
			return false
		}
		remaining = remaining[sent:]
	}
	return true
}

send_event :: proc(stream: ^Stream, event: string, data: string) -> bool {
	builder := strings.builder_make(context.temp_allocator)
	if event != "" {
		strings.write_string(&builder, "event: ")
		strings.write_string(&builder, event)
		strings.write_byte(&builder, '\n')
	}
	rest := data
	for line in strings.split_lines_iterator(&rest) {
		strings.write_string(&builder, "data: ")
		strings.write_string(&builder, line)
		strings.write_byte(&builder, '\n')
	}
	strings.write_byte(&builder, '\n')
	return stream_write(stream, builder.buf[:])
}

stream_close :: proc(stream: ^Stream) {
	sync.mutex_lock(&stream.mutex)
	defer sync.mutex_unlock(&stream.mutex)
	stream.broken = true
	net.shutdown(stream.socket, .Both)
}

stream_until_closed :: proc(stream: ^Stream, heartbeat := 15 * time.Second) {
	net.set_option(stream.socket, .Receive_Timeout, heartbeat)
	scratch: [512]byte
	for {
		read, err := net.recv_tcp(stream.socket, scratch[:])
		#partial switch err {
		case .Timeout, .Would_Block:
			if !stream_write(stream, transmute([]byte)string(":\n\n")) {
				return
			}
			continue
		}
		if err != nil || read == 0 {
			return
		}
	}
}
