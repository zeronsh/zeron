package http

import "core:bytes"
import "core:log"
import "core:mem/virtual"
import "core:net"
import "core:strconv"
import "core:strings"
import "core:thread"

MAX_HEAD_BYTES :: 64 * 1024
MAX_BODY_BYTES :: 8 * 1024 * 1024

@(private)
Connection :: struct {
	socket:  net.TCP_Socket,
	handler: Handler,
	logger:  log.Logger,
}

listen_and_serve :: proc(port: int, handler: Handler) -> net.Network_Error {
	listener := net.listen_tcp({address = net.IP4_Any, port = port}) or_return
	defer net.close(listener)
	log.infof("listening on :%d", port)
	for {
		socket, _, err := net.accept_tcp(listener)
		if err != nil {
			log.warnf("accept failed: %v", err)
			continue
		}
		thread.create_and_start_with_poly_data(
			Connection{socket = socket, handler = handler, logger = context.logger},
			serve_connection,
			self_cleanup = true,
		)
	}
}

@(private)
serve_connection :: proc(connection: Connection) {
	context.logger = connection.logger
	defer net.close(connection.socket)

	arena: virtual.Arena
	if virtual.arena_init_growing(&arena) != nil {
		return
	}
	defer virtual.arena_destroy(&arena)
	context.allocator = virtual.arena_allocator(&arena)
	context.temp_allocator = context.allocator

	response: Response
	response_init(&response)
	response.socket = connection.socket
	request, status := read_request(connection.socket)
	if status == 200 {
		connection.handler(&request, &response)
	} else {
		respond_text(&response, status, status_text(status))
	}
	if response.stream != nil {
		return
	}

	head := strings.builder_make()
	write_head(&head, &response)
	send_all(connection.socket, head.buf[:])
	send_all(connection.socket, response.body[:])
}

@(private)
read_request :: proc(socket: net.TCP_Socket) -> (request: Request, status: int) {
	buffer := make([dynamic]byte, 0, 4096)
	chunk: [4096]byte
	head_end := -1
	for head_end < 0 {
		if len(buffer) > MAX_HEAD_BYTES {
			return {}, 431
		}
		read, err := net.recv_tcp(socket, chunk[:])
		if err != nil || read == 0 {
			return {}, 400
		}
		append(&buffer, ..chunk[:read])
		head_end = bytes.index(buffer[:], {'\r', '\n', '\r', '\n'})
	}

	head := string(buffer[:head_end])
	request_line, _ := strings.split_lines_iterator(&head)
	method, _, rest := strings.partition(request_line, " ")
	target, _, _ := strings.partition(rest, " ")
	if method == "" || target == "" {
		return {}, 400
	}
	request.method = method
	request.path, request.query = split_target(target)
	request.headers = make(map[string]string)
	for line in strings.split_lines_iterator(&head) {
		name, _, value := strings.partition(line, ":")
		request.headers[strings.to_lower(strings.trim_space(name))] = strings.trim_space(value)
	}

	if _, chunked := request.headers["transfer-encoding"]; chunked {
		return {}, 501
	}
	length := 0
	if text, ok := request.headers["content-length"]; ok {
		parsed, parsed_ok := strconv.parse_int(text, 10)
		if !parsed_ok || parsed < 0 {
			return {}, 400
		}
		length = parsed
	}
	if length > MAX_BODY_BYTES {
		return {}, 413
	}
	body_start := head_end + 4
	for len(buffer) - body_start < length {
		read, err := net.recv_tcp(socket, chunk[:])
		if err != nil || read == 0 {
			return {}, 400
		}
		append(&buffer, ..chunk[:read])
	}
	request.body = buffer[body_start:][:length]
	return request, 200
}

@(private)
send_all :: proc(socket: net.TCP_Socket, data: []byte) {
	remaining := data
	for len(remaining) > 0 {
		sent, err := net.send_tcp(socket, remaining)
		if err != nil {
			return
		}
		remaining = remaining[sent:]
	}
}
