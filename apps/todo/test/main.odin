package todo_test

import "core:fmt"
import "core:os"
import "core:time"
import iface "../interface"
import zp "../../../plugin/zsp"
import m "../model"
import "../space"
import ui "libs:zgx"
import zc "libs:zsp/client"

USAGE :: "todo_test <todo> <plugins> <a> <b>: drives device a's interface headless, device b's from a second process\n"

WAIT :: 30 * time.Second

failures := 0

check :: proc(ok: bool, what: string) -> bool {
	if ok {
		fmt.println("todo_test: ok:", what)
	} else {
		failures += 1
		fmt.eprintln("todo_test: FAILED:", what)
	}
	return ok
}

Device :: struct {
	node:   os.Process,
	engine: os.Process,
}

start :: proc(todo, plugins, dir: string) -> (d: Device, ok: bool) {
	if !space.provision(dir) {
		return
	}
	space.forget_gate(dir)
	err: os.Error
	if d.node, err = os.process_start({command = {todo, "--protocol", dir}, stdout = os.stdout, stderr = os.stderr}); err != nil {
		return
	}
	if d.engine, err = os.process_start({command = {todo, "--engine", dir, plugins}, stdout = os.stdout, stderr = os.stderr}); err != nil {
		_ = os.process_kill(d.node)
		return
	}
	return d, true
}

stop :: proc(d: Device) {
	_ = os.process_kill(d.engine)
	_ = os.process_kill(d.node)
	_, _ = os.process_wait(d.engine, time.Second)
	_, _ = os.process_wait(d.node, time.Second)
}

Shown :: struct {
	h:     ui.Headless,
	texts: []string,
	shown: bool,
}

pump_until :: proc(h: ui.Headless, done: proc(data: rawptr) -> bool, data: rawptr, wait := WAIT) -> bool {
	start := time.tick_now()
	last := start
	for !done(data) && time.tick_since(start) < wait {
		time.sleep(5 * time.Millisecond)
		now := time.tick_now()
		ui.wait(h, time.duration_milliseconds(time.tick_diff(last, now)))
		last = now
		free_all(context.temp_allocator)
	}
	return done(data)
}

as_shown :: proc(data: rawptr) -> bool {
	s := (^Shown)(data)
	for t in s.texts {
		if ui.has_text(s.h, t) != s.shown {
			return false
		}
	}
	return true
}

comes_to_show :: proc(h: ui.Headless, texts: ..string) -> bool {
	s := Shown{h, texts, true}
	return pump_until(h, as_shown, &s)
}

comes_to_hide :: proc(h: ui.Headless, texts: ..string) -> bool {
	s := Shown{h, texts, false}
	return pump_until(h, as_shown, &s)
}

Probe :: struct {
	client:   ^zc.Client,
	answered: bool,
	served:   bool,
}

probe: Probe

engine_serves :: proc(h: ui.Headless) -> bool {
	probe.client = zp.open_given()
	start := time.tick_now()
	for !probe.served && time.tick_since(start) < WAIT {
		probe.answered = false
		asked := m.ask_for(probe.client, m.CLEAR, nil, proc(_: rawptr, fault: Maybe(zc.Fault)) {
			probe.answered = true
			probe.served = fault == nil
		}) == ""
		if asked {
			pump_until(h, proc(_: rawptr) -> bool {return probe.answered}, nil)
		}
		if !probe.served {
			pump_until(h, proc(_: rawptr) -> bool {return false}, nil, 100 * time.Millisecond)
		}
	}
	return probe.served
}

interface_of :: proc(dir, plugins: string) -> ui.Headless {
	iface.setup(dir, plugins)
	h := ui.headless(440, 600)
	ui.mount(h, iface.app())
	return h
}

watch :: proc(dir, plugins: string, texts: []string, hidden: []string) -> int {
	h := interface_of(dir, plugins)
	if !comes_to_show(h, ..texts) || !comes_to_hide(h, ..hidden) {
		fmt.eprintfln("todo_test: device %s never showed all of %q", dir, texts)
		return 1
	}
	fmt.printfln("todo_test: device %s shows %q", dir, texts)
	return 0
}

second_device_shows :: proc(b, plugins: string, texts: ..string) -> bool {
	command := make([dynamic]string, context.temp_allocator)
	append(&command, os.args[0], "--watch", b, plugins)
	append(&command, ..texts)
	p, err := os.process_start({command = command[:], stdout = os.stdout, stderr = os.stderr})
	if err != nil {
		return false
	}
	state, waited := os.process_wait(p, WAIT + 30 * time.Second)
	if waited != nil {
		_ = os.process_kill(p)
		return false
	}
	return state.exited && state.exit_code == 0
}

main :: proc() {
	if len(os.args) >= 5 && os.args[1] == "--watch" {
		texts := os.args[4:]
		hidden: []string
		for t, i in texts {
			if t == "--not" {
				texts, hidden = os.args[4:][:i], os.args[4:][i + 1:]
				break
			}
		}
		os.exit(watch(os.args[2], os.args[3], texts, hidden))
	}
	if len(os.args) != 5 {
		os.write_string(os.stderr, USAGE)
		os.exit(2)
	}
	todo, plugins, a, b := os.args[1], os.args[2], os.args[3], os.args[4]
	device_a, a_up := start(todo, plugins, a)
	device_b, b_up := start(todo, plugins, b)
	if check(a_up && b_up, "both devices' nodes and engines start") {
		drive(a, b, plugins)
	}
	stop(device_a)
	stop(device_b)
	if failures > 0 {
		fmt.eprintfln("todo_test: %d check(s) failed", failures)
		os.exit(1)
	}
	fmt.println("todo_test: passed")
}

drive :: proc(a, b, plugins: string) {
	h := interface_of(a, plugins)
	check(ui.has_text(h, "Todo"), "the interface lays out its title bar")
	check(comes_to_show(h, "Online"), "the interface's own client reaches the node")
	check(comes_to_show(h, "All clear", "0 of 0 done"), "todo shows its empty list and stats its counts, each in its slot")
	check(engine_serves(h), "device a's engine serves the todo methods")

	check(ui.type_text(h, "Buy milk\n"), "a todo is typed into the field and entered")
	check(comes_to_show(h, "Buy milk", "0 of 1 done"), "the engine's service adds it, and both plugins see the row")
	check(!ui.has_text(h, "All clear"), "the list is no longer empty")

	check(ui.click(h, "Buy milk"), "the todo is clicked")
	check(comes_to_show(h, "1 of 1 done", "Clear done"), "the service toggles it, and stats counts it done")

	check(second_device_shows(b, plugins, "Buy milk", "1 of 1 done"), "device b, through the relay, shows it done")

	check(ui.click(h, "Clear done"), "clear done is clicked")
	check(comes_to_show(h, "All clear", "0 of 0 done") && comes_to_hide(h, "Buy milk"), "the service clears it")
	check(second_device_shows(b, plugins, "All clear", "0 of 0 done", "--not", "Buy milk"), "device b sees it cleared")
	zp.destroy(probe.client)
}
