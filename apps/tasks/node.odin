package tasks

import "core:crypto"
import "core:encoding/hex"
import "core:strings"
import "core:sync"
import "core:time"
import "libs:odinlibs/nbio"
import zc "libs:zsp/client"
import "libs:zsp/host"
import "libs:zsp/zsp"

TASK_SCOPE :: 1
TASK_LIST :: "tasks"
TASK_ORDER :: "@list:" + TASK_LIST
TASKS_SHOWN_AT_MOST :: 1000

Tasks_Table := zc.Table{zc.string_column("title", 16), zc.boolean_column("done", 17)}
TITLE_COLUMN :: 0
DONE_COLUMN :: 1

Add_Task :: struct {
	title: string,
}

Set_Done :: struct {
	id:   zc.Id,
	done: bool,
}

Remove_Task :: struct {
	id: zc.Id,
}

Command :: union {
	Add_Task,
	Set_Done,
	Remove_Task,
}

Task_Seen :: struct {
	id:    zc.Id,
	title: string,
	done:  bool,
}

Snapshot :: struct {
	tasks:  []Task_Seen,
	total:  int,
	status: zc.Answer_Status,
}

Node :: struct {
	dir:        string,
	space:      zsp.Key32,
	credential: string,
	host:       host.Host,
	client:     ^zc.Client,
	asking:     ^zc.Asking,
	failure:    string,
	mutex:      sync.Mutex,
	loop:       ^nbio.Event_Loop,
	commands:   [dynamic]Command,
	linked:     bool,
}

node_credential :: proc() -> string {
	secret: [32]byte
	crypto.rand_bytes(secret[:])
	return string(hex.encode(secret[:]))
}

authenticate :: proc(data: rawptr, s: ^zsp.Session, credential: []byte) {
	n := (^Node)(data)
	if s.role == .Peer {
		zsp.session_accept(s)
		return
	}
	if crypto.compare_constant_time(credential, transmute([]byte)n.credential) == 1 {
		zsp.session_accept(s, {{scope = TASK_SCOPE, rights = {.Read, .Write}}})
		return
	}
	zsp.session_refuse(s)
}

send :: proc(n: ^Node, command: Command) {
	sync.mutex_lock(&n.mutex)
	append(&n.commands, command)
	loop := n.loop
	sync.mutex_unlock(&n.mutex)
	if loop != nil {
		nbio.wake_up(loop)
	}
}

order_now :: proc() -> u64 {
	return u64(time.to_unix_nanoseconds(time.now()) / i64(time.Millisecond))
}

apply :: proc(n: ^Node, command: Command) {
	switch c in command {
	case Add_Task:
		adding := c
		zc.write(n.client, TASK_SCOPE, proc(ch: ^zc.Change, data: rawptr) {
			adding := (^Add_Task)(data)
			zc.insert(ch, Tasks_Table, TASK_LIST, order_now(), {{"title", adding.title}, {"done", false}})
		}, &adding)
		delete(c.title)
	case Set_Done:
		setting := c
		zc.write(n.client, TASK_SCOPE, proc(ch: ^zc.Change, data: rawptr) {
			setting := (^Set_Done)(data)
			zc.set(ch, setting.id, Tasks_Table, {{"done", setting.done}})
		}, &setting)
	case Remove_Task:
		removing := c
		zc.write(n.client, TASK_SCOPE, proc(ch: ^zc.Change, data: rawptr) {
			zc.delete_row(ch, (^Remove_Task)(data).id)
		}, &removing)
	}
}

answered :: proc(data: rawptr, a: ^zc.Answer) {
	snapshot := new(Snapshot)
	snapshot.total = a.total
	snapshot.status = a.status
	snapshot.tasks = make([]Task_Seen, len(a.rows))
	for row, i in a.rows {
		title, _ := row.values[TITLE_COLUMN].(string)
		done, _ := row.values[DONE_COLUMN].(bool)
		snapshot.tasks[i] = {id = row.id, title = strings.clone(title), done = done}
	}
	show_snapshot(snapshot)
}

snapshot_free :: proc(s: ^Snapshot) {
	for task in s.tasks {
		delete(task.title)
	}
	delete(s.tasks)
	free(s)
}

relay_linked :: proc(n: ^Node) -> bool {
	for dialer in n.host.dialers {
		if dialer.state == .Up {
			return true
		}
	}
	return false
}

node_fail :: proc(n: ^Node, why: string) {
	n.failure = why
	show_failure(why)
}

node_run :: proc(n: ^Node) {
	if !host.host_init(&n.host, {dir = n.dir, full = true, data = n, authenticate = authenticate}) {
		node_fail(n, "the node could not start in this directory")
		return
	}
	defer host.host_destroy(&n.host)
	opened := host.space_open(&n.host, n.space)
	if opened == nil {
		node_fail(n, "the space here could not be opened")
		return
	}
	if key, url, have, _ := host.dir_relay(n.dir); have {
		host.dial(&n.host, opened, key, url)
	}
	n.client = zc.open_in_process(&n.host, n.credential)
	question := zc.Question {
		scope  = TASK_SCOPE,
		table  = Tasks_Table,
		filter = zc.in_list(TASK_LIST),
		order  = {TASK_ORDER},
		limit  = TASKS_SHOWN_AT_MOST,
	}
	asking, err := zc.ask(n.client, question, answered, n)
	if asking == nil {
		node_fail(n, err)
		return
	}
	n.asking = asking
	sync.mutex_lock(&n.mutex)
	n.loop = n.host.loop
	sync.mutex_unlock(&n.mutex)
	for host.host_turn(&n.host) {
		sync.mutex_lock(&n.mutex)
		waiting := n.commands
		n.commands = {}
		sync.mutex_unlock(&n.mutex)
		for command in waiting {
			apply(n, command)
		}
		delete(waiting)
		if linked := relay_linked(n); linked != n.linked {
			n.linked = linked
			show_link(linked)
		}
	}
	zc.ask_stop(n.asking)
	zc.close(n.client)
}
