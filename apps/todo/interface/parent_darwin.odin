package interface

import "core:os"
import "core:sys/kqueue"
import "core:thread"

ends_with_parent :: proc() {
	parent := os.get_ppid()
	if parent == 1 {
		os.exit(0)
	}
	queue, err := kqueue.kqueue()
	if err != nil {
		os.exit(1)
	}
	change := [1]kqueue.KEvent{{
		ident  = uintptr(parent),
		filter = .Proc,
		flags  = {.Add, .One_Shot},
		fflags = {fproc = {.Exit}},
	}}
	if _, failed := kqueue.kevent(queue, change[:], nil, nil); failed != nil || os.get_ppid() != parent {
		os.exit(1)
	}
	thread.create_and_start_with_poly_data(queue, await_parent)
}

await_parent :: proc(queue: kqueue.KQ) {
	event: [1]kqueue.KEvent
	for {
		n, err := kqueue.kevent(queue, nil, event[:], nil)
		if n > 0 {
			os.exit(0)
		}
		if err != nil && err != .EINTR {
			os.exit(1)
		}
	}
}
