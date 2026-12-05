package websocket

import "core:bytes"
import "core:c"
import "core:crypto"
import "core:crypto/legacy/sha1"
import "core:encoding/base64"
import "core:encoding/endian"
import "core:strings"
import "core:sys/posix"
import curl "vendor:curl"

MAX_MESSAGE_BYTES :: 64 * 1024 * 1024
MAX_HANDSHAKE_BYTES :: 16 * 1024
ACCEPT_GUID :: "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"

Opcode :: enum u8 {
	Continuation = 0x0,
	Text         = 0x1,
	Binary       = 0x2,
	Close        = 0x8,
	Ping         = 0x9,
	Pong         = 0xA,
}

Error :: enum {
	None,
	Invalid_Url,
	Connect_Failed,
	Handshake_Failed,
	Protocol_Error,
	Message_Too_Large,
	Timed_Out,
	Closed,
}

Message :: struct {
	opcode: Opcode,
	data:   []byte,
}

Conn :: struct {
	handle:          ^curl.CURL,
	socket:          posix.FD,
	buffer:        [dynamic]byte,
	consumed:        int,
	message:         [dynamic]byte,
	fragment_opcode: Opcode,
	fragmented:      bool,
	close_sent:      bool,
}

Dial_Options :: struct {
	protocols:  []string,
	headers:    []string,
	timeout_ms: int,
}

dial :: proc(url: string, options: Dial_Options = {}, allocator := context.allocator) -> (conn: ^Conn, err: Error) {
	context.allocator = allocator
	target, target_ok := parse_url(url)
	if !target_ok {
		return nil, .Invalid_Url
	}
	timeout_ms := options.timeout_ms if options.timeout_ms > 0 else 30_000

	conn = new(Conn)
	conn.buffer = make([dynamic]byte, 0, 64 * 1024)
	conn.message = make([dynamic]byte)
	defer if err != nil {
		destroy(conn)
		conn = nil
	}

	conn.handle = curl.easy_init()
	if conn.handle == nil {
		return conn, .Connect_Failed
	}
	connect_url := strings.clone_to_cstring(strings.concatenate({target.scheme, "://", target.authority, "/"}, context.temp_allocator), context.temp_allocator)
	curl.easy_setopt(conn.handle, .URL, connect_url)
	curl.easy_setopt(conn.handle, .CONNECT_ONLY, c.long(1))
	curl.easy_setopt(conn.handle, .NOSIGNAL, c.long(1))
	curl.easy_setopt(conn.handle, .CONNECTTIMEOUT_MS, c.long(timeout_ms))
	if curl.easy_perform(conn.handle) != .E_OK {
		return conn, .Connect_Failed
	}
	socket: curl.socket_t
	if curl.easy_getinfo(conn.handle, .ACTIVESOCKET, &socket) != .E_OK || socket == curl.SOCKET_BAD {
		return conn, .Connect_Failed
	}
	conn.socket = posix.FD(socket)

	nonce: [16]byte
	crypto.rand_bytes(nonce[:])
	key := base64.encode(nonce[:], allocator = context.temp_allocator)

	request := strings.builder_make(context.temp_allocator)
	strings.write_string(&request, "GET ")
	strings.write_string(&request, target.path)
	strings.write_string(&request, " HTTP/1.1\r\nHost: ")
	strings.write_string(&request, target.authority)
	strings.write_string(&request, "\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: ")
	strings.write_string(&request, key)
	strings.write_string(&request, "\r\n")
	if len(options.protocols) > 0 {
		strings.write_string(&request, "Sec-WebSocket-Protocol: ")
		for protocol, index in options.protocols {
			if index > 0 {
				strings.write_string(&request, ", ")
			}
			strings.write_string(&request, protocol)
		}
		strings.write_string(&request, "\r\n")
	}
	for header in options.headers {
		strings.write_string(&request, header)
		strings.write_string(&request, "\r\n")
	}
	strings.write_string(&request, "\r\n")
	send_all(conn, request.buf[:], timeout_ms) or_return

	head_end := -1
	for head_end < 0 {
		if len(conn.buffer) > MAX_HANDSHAKE_BYTES {
			return conn, .Handshake_Failed
		}
		wait(conn, {.IN}, timeout_ms) or_return
		fill(conn) or_return
		head_end = bytes.index(conn.buffer[:], {'\r', '\n', '\r', '\n'})
	}
	if !accepts(string(conn.buffer[:head_end]), key) {
		return conn, .Handshake_Failed
	}
	conn.consumed = head_end + 4
	return conn, nil
}

destroy :: proc(conn: ^Conn) {
	if conn.handle != nil {
		curl.easy_cleanup(conn.handle)
	}
	delete(conn.buffer)
	delete(conn.message)
	free(conn)
}

close :: proc(conn: ^Conn, code: u16 = 1000, reason: string = "") {
	if !conn.close_sent {
		payload: [125]byte
		endian.put_u16(payload[:2], .Big, code)
		length := 2 + copy(payload[2:], reason)
		write(conn, .Close, payload[:length])
		conn.close_sent = true
	}
	destroy(conn)
}

write :: proc(conn: ^Conn, opcode: Opcode, payload: []byte, timeout_ms := 30_000) -> Error {
	header: [14]byte
	header[0] = 0x80 | u8(opcode)
	length := len(payload)
	size := 2
	switch {
	case length < 126:
		header[1] = 0x80 | u8(length)
	case length <= 0xFFFF:
		header[1] = 0x80 | 126
		endian.put_u16(header[2:4], .Big, u16(length))
		size = 4
	case:
		header[1] = 0x80 | 127
		endian.put_u64(header[2:10], .Big, u64(length))
		size = 10
	}
	mask: [4]byte
	crypto.rand_bytes(mask[:])
	copy(header[size:], mask[:])
	size += 4

	frame := make([]byte, size + length, context.temp_allocator)
	copy(frame, header[:size])
	for value, index in payload {
		frame[size + index] = value ~ mask[index & 3]
	}
	return send_all(conn, frame, timeout_ms)
}

wait :: proc(conn: ^Conn, events: posix.Poll_Event, timeout_ms: int) -> Error {
	descriptor := posix.pollfd{fd = conn.socket, events = events}
	for {
		ready := posix.poll(&descriptor, 1, c.int(timeout_ms))
		switch {
		case ready > 0:
			return nil
		case ready == 0:
			return .Timed_Out
		case posix.errno() != .EINTR:
			return .Closed
		}
	}
}

fill :: proc(conn: ^Conn) -> Error {
	if conn.consumed > 0 && conn.consumed * 2 >= len(conn.buffer) {
		remaining := copy(conn.buffer[:], conn.buffer[conn.consumed:])
		resize(&conn.buffer, remaining)
		conn.consumed = 0
	}
	chunk: [64 * 1024]byte
	for {
		received: c.size_t
		#partial switch curl.easy_recv(conn.handle, raw_data(chunk[:]), len(chunk), &received) {
		case .E_OK:
			if received == 0 {
				return .Closed
			}
			append(&conn.buffer, ..chunk[:received])
		case .E_AGAIN:
			return nil
		case:
			return .Closed
		}
	}
}

next :: proc(conn: ^Conn) -> (message: Message, ok: bool, err: Error) {
	for {
		available := conn.buffer[conn.consumed:]
		if len(available) < 2 {
			return {}, false, nil
		}
		final := available[0] & 0x80 != 0
		opcode := Opcode(available[0] & 0x0F)
		masked := available[1] & 0x80 != 0
		length := u64(available[1] & 0x7F)
		offset := 2
		switch length {
		case 126:
			if len(available) < 4 {
				return {}, false, nil
			}
			length = u64(endian.unchecked_get_u16be(available[2:4]))
			offset = 4
		case 127:
			if len(available) < 10 {
				return {}, false, nil
			}
			length = endian.unchecked_get_u64be(available[2:10])
			offset = 10
		}
		if length > MAX_MESSAGE_BYTES {
			return {}, false, .Message_Too_Large
		}
		mask: [4]byte
		if masked {
			if len(available) < offset + 4 {
				return {}, false, nil
			}
			copy(mask[:], available[offset:offset + 4])
			offset += 4
		}
		if u64(len(available) - offset) < length {
			return {}, false, nil
		}
		payload := available[offset:][:length]
		conn.consumed += offset + int(length)
		if masked {
			for &value, index in payload {
				value ~= mask[index & 3]
			}
		}

		switch opcode {
		case .Ping:
			write(conn, .Pong, payload) or_return
		case .Pong:
		case .Close:
			if !conn.close_sent {
				write(conn, .Close, payload[:min(len(payload), 2)])
				conn.close_sent = true
			}
			clear(&conn.message)
			append(&conn.message, ..payload)
			return {.Close, conn.message[:]}, true, nil
		case .Text, .Binary:
			if conn.fragmented {
				return {}, false, .Protocol_Error
			}
			clear(&conn.message)
			append(&conn.message, ..payload)
			if final {
				return {opcode, conn.message[:]}, true, nil
			}
			conn.fragmented = true
			conn.fragment_opcode = opcode
		case .Continuation:
			if !conn.fragmented {
				return {}, false, .Protocol_Error
			}
			if len(conn.message) + len(payload) > MAX_MESSAGE_BYTES {
				return {}, false, .Message_Too_Large
			}
			append(&conn.message, ..payload)
			if final {
				conn.fragmented = false
				return {conn.fragment_opcode, conn.message[:]}, true, nil
			}
		case:
			return {}, false, .Protocol_Error
		}
	}
}

read :: proc(conn: ^Conn, timeout_ms: int) -> (message: Message, err: Error) {
	for {
		found: bool
		message, found = next(conn) or_return
		if found {
			return message, nil
		}
		wait(conn, {.IN}, timeout_ms) or_return
		fill(conn) or_return
	}
}

close_code :: proc(message: Message) -> (code: u16, reason: string) {
	if message.opcode != .Close || len(message.data) < 2 {
		return 1005, ""
	}
	return endian.unchecked_get_u16be(message.data[:2]), string(message.data[2:])
}

@(private)
send_all :: proc(conn: ^Conn, data: []byte, timeout_ms: int) -> Error {
	remaining := data
	for len(remaining) > 0 {
		sent: c.size_t
		#partial switch curl.easy_send(conn.handle, raw_data(remaining), len(remaining), &sent) {
		case .E_OK:
			remaining = remaining[sent:]
		case .E_AGAIN:
			wait(conn, {.OUT}, timeout_ms) or_return
		case:
			return .Closed
		}
	}
	return nil
}

@(private)
Url :: struct {
	scheme:    string,
	authority: string,
	path:      string,
}

@(private)
parse_url :: proc(url: string) -> (target: Url, ok: bool) {
	scheme, _, rest := strings.partition(url, "://")
	switch scheme {
	case "ws", "http":
		target.scheme = "http"
	case "wss", "https":
		target.scheme = "https"
	case:
		return {}, false
	}
	slash := strings.index_byte(rest, '/')
	if slash < 0 {
		target.authority = rest
		target.path = "/"
	} else {
		target.authority = rest[:slash]
		target.path = rest[slash:]
	}
	return target, target.authority != ""
}

@(private)
accepts :: proc(head: string, key: string) -> bool {
	lines := head
	status_line, _ := strings.split_lines_iterator(&lines)
	if !strings.has_prefix(status_line, "HTTP/1.1 101") {
		return false
	}
	ctx: sha1.Context
	sha1.init(&ctx)
	sha1.update(&ctx, transmute([]byte)key)
	sha1.update(&ctx, transmute([]byte)string(ACCEPT_GUID))
	digest: [sha1.DIGEST_SIZE]byte
	sha1.final(&ctx, digest[:])
	expected := base64.encode(digest[:], allocator = context.temp_allocator)
	for line in strings.split_lines_iterator(&lines) {
		name, _, value := strings.partition(line, ":")
		if strings.equal_fold(strings.trim_space(name), "sec-websocket-accept") {
			return strings.trim_space(value) == expected
		}
	}
	return false
}
