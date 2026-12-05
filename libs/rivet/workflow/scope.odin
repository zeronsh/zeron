package workflow

import "base:runtime"
import "core:fmt"
import "core:mem/virtual"
import "core:sync"

@(private)
begin_entry :: proc(wf: ^Workflow) -> Error {
	if wf.in_progress {
		return Failure{kind = .Entry_In_Progress, message = "Cannot start a new workflow entry while another is in progress."}
	}
	if evicted(wf) {
		return Suspend{reason = .Evicted}
	}
	wf.in_progress = true
	return nil
}

@(private)
end_entry :: proc(wf: ^Workflow) {
	wf.in_progress = false
}

@(private)
claim_name :: proc(wf: ^Workflow, name: string) -> Error {
	allocator := scope_allocator(wf.scope)
	if wf.used == nil {
		wf.used = make(map[string]struct {}, allocator)
	}
	if name in wf.used {
		return diverged("Duplicate entry name \"%s\" at location \"%s\". Each step/loop/sleep/join/race must have a unique name within its scope.", name, wf.key)
	}
	wf.used[clone_string(name, allocator)] = {}
	return nil
}

@(private)
locate :: proc(wf: ^Workflow, name: string) -> (location: []Path_Segment, key: string) {
	allocator := scope_allocator(wf.scope)
	index := register_name(&wf.runner.store, name)
	location = make([]Path_Segment, len(wf.location) + 1, allocator)
	copy(location, wf.location)
	location[len(wf.location)] = index
	return location, child_key(wf.key, name, allocator)
}

@(private)
child_scope :: proc(parent: ^Workflow, location: []Path_Segment, key: string, scope: ^Scope, cancel: ^Cancel) -> Workflow {
	return {runner = parent.runner, location = location, key = key, cancel = cancel, scope = scope, checkpoint = parent.checkpoint}
}

@(private)
mark_visited :: proc(runner: ^Runner, key: string) {
	if key in runner.visited {
		return
	}
	runner.visited[clone_string(key, runtime.heap_allocator())] = {}
}

@(private)
forget_visited :: proc(runner: ^Runner, key: string) {
	if key not_in runner.visited {
		return
	}
	stored, _ := delete_key(&runner.visited, key)
	delete(stored, runtime.heap_allocator())
}

@(private)
mark_settled :: proc(runner: ^Runner, location: []Path_Segment) {
	for key, entry in runner.store.entries {
		if location_has_prefix(location, entry.location) {
			mark_visited(runner, key)
		}
	}
}

@(private)
mark_finished_iterations :: proc(runner: ^Runner, loop_location: []Path_Segment, resume: u32) {
	loop_index := loop_location[len(loop_location) - 1].(u32)
	for key, entry in runner.store.entries {
		if len(entry.location) <= len(loop_location) || !location_has_prefix(loop_location, entry.location) {
			continue
		}
		marker, is_marker := entry.location[len(loop_location)].(Loop_Marker)
		if is_marker && marker.loop == loop_index && marker.iteration < resume {
			mark_visited(runner, key)
		}
	}
}

@(private)
validate_complete :: proc(wf: ^Workflow) -> Error {
	runner := wf.runner
	sync.mutex_guard(&runner.lock)
	for key in runner.store.entries {
		if key_under(key, wf.key) && key not_in runner.visited {
			return diverged("Entry \"%s\" exists in history but was not visited. Workflow code may have changed. Use workflow.removed() to handle migrations.", key)
		}
	}
	return nil
}

@(private)
has_unvisited :: proc(wf: ^Workflow, exclude: string) -> bool {
	runner := wf.runner
	for key in runner.store.entries {
		if key != exclude && key_under(key, wf.key) && key not_in runner.visited {
			return true
		}
	}
	return false
}

@(private)
take_prefix :: proc(runner: ^Runner, prefix: []Path_Segment, removal: ^Pending_Removal) {
	scratch := runner_scratch(runner)
	doomed := make([dynamic]^Entry, scratch)
	for _, entry in runner.store.entries {
		if location_has_prefix(prefix, entry.location) {
			append(&doomed, entry)
		}
	}
	for entry in doomed {
		append(&removal.keys, metadata_key(entry.id, scratch))
		forget_visited(runner, entry.key)
		remove_entry(&runner.store, entry)
	}
	start := history_key(prefix, scratch)
	if end, bounded := prefix_upper_bound(start, scratch); bounded {
		append(&removal.ranges, Key_Range{start = start, end = end})
	}
}

@(private)
new_removal :: proc(runner: ^Runner) -> ^Pending_Removal {
	scratch := runner_scratch(runner)
	removal := new(Pending_Removal, scratch)
	removal.keys = make([dynamic][]byte, scratch)
	removal.ranges = make([dynamic]Key_Range, scratch)
	return removal
}

@(private)
runner_scratch :: proc(runner: ^Runner) -> runtime.Allocator {
	return virtual.arena_allocator(&runner.scratch)
}

@(private)
now_ms :: proc(runner: ^Runner) -> i64 {
	return runner.driver.now(runner.driver.data)
}

@(private)
type_mismatch :: proc(expected: string, name: string, key: string, found: Entry_Kind) -> Error {
	return diverged("Expected %s \"%s\" at %s, found %s", expected, name, key, ENTRY_TYPE_NAMES[entry_type(found)])
}

@(private)
find_branch :: proc(branches: []Branch_Record, name: string) -> ^Branch_Record {
	for &branch in branches {
		if branch.name == name {
			return &branch
		}
	}
	return nil
}

@(private)
missing_branch :: proc(kind: string, branch: string, name: string) -> Error {
	return Failure{kind = .History_Diverged, message = fmt.aprintf("Expected %s branch \"%s\" in \"%s\"", kind, branch, name)}
}
