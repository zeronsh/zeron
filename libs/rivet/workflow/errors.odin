package workflow

import "base:runtime"
import "core:fmt"
import "core:strings"
import "core:time"
import "libs:rivet"

Error :: union {
	Suspend,
	Failure,
}

Suspend :: struct {
	reason:   Suspend_Reason,
	deadline: i64,
}

Suspend_Reason :: enum {
	Sleep,
	Retry,
	Evicted,
	Rollback_Stop,
}

Failure :: struct {
	kind:     Failure_Kind,
	name:     string,
	message:  string,
	attempts: int,
	cause:    rivet.Error,
	reported: bool,
}

Failure_Kind :: enum {
	Error,
	Critical,
	Timeout,
	Exhausted,
	Rollback,
	Join,
	Race,
	History_Diverged,
	Entry_In_Progress,
	Missing_Rollback_Checkpoint,
	Storage,
	Corrupt_History,
}

Step_Catch :: bit_set[Step_Catch_Kind]

Step_Catch_Kind :: enum {
	Critical,
	Timeout,
	Exhausted,
	Rollback,
}

Block_Catch :: bit_set[Block_Catch_Kind]

Block_Catch_Kind :: enum {
	Step,
	Join,
	Race,
	Rollback,
}

DEFAULT_STEP_CATCH :: Step_Catch{.Critical, .Timeout, .Exhausted}
DEFAULT_BLOCK_CATCH :: Block_Catch{.Step, .Join, .Race}

Error_Event :: union {
	Step_Error_Event,
	Rollback_Error_Event,
	Workflow_Error_Event,
}

Step_Error_Event :: struct {
	workflow_id:       string,
	step:              string,
	attempt:           int,
	max_retries:       int,
	remaining_retries: int,
	will_retry:        bool,
	retry_delay:       Maybe(time.Duration),
	retry_at:          Maybe(i64),
	error:             Error_Info,
}

Rollback_Error_Event :: struct {
	workflow_id: string,
	step:        string,
	error:       Error_Info,
}

Workflow_Error_Event :: struct {
	workflow_id: string,
	error:       Error_Info,
}

critical :: proc(message: string) -> rivet.Error {
	return rivet.Remote_Error{status = 500, group = ERROR_GROUP, code = CODE_CRITICAL, message = message}
}

rollback_error :: proc(message: string) -> rivet.Error {
	return rivet.Remote_Error{status = 500, group = ERROR_GROUP, code = CODE_ROLLBACK, message = message}
}

fail :: proc(message: string, cause: rivet.Error = nil) -> Error {
	return Failure{kind = .Error, message = message, cause = cause}
}

fail_with_rollback :: proc(message: string) -> Error {
	return Failure{kind = .Rollback, message = message, cause = rollback_error(message)}
}

is_suspend :: proc(err: Error) -> bool {
	_, suspended := err.(Suspend)
	return suspended
}

error_info :: proc(err: Error, allocator := context.allocator) -> Error_Info {
	switch value in err {
	case Suspend:
		switch value.reason {
		case .Sleep, .Retry:
			return {name = "SleepError", message = "Workflow is sleeping"}
		case .Evicted:
			return {name = "EvictedError", message = "Workflow evicted"}
		case .Rollback_Stop:
			return {name = "RollbackStopError", message = "Rollback traversal halted"}
		}
	case Failure:
		return {name = FAILURE_NAMES[value.kind], message = value.message}
	}
	return {name = "Error", message = "unknown error"}
}

error_text :: proc(err: Error, allocator := context.allocator) -> string {
	info := error_info(err)
	return strings.concatenate({info.name, ": ", info.message}, allocator)
}

@(private)
ERROR_GROUP :: "workflow"
@(private)
CODE_CRITICAL :: "critical"
@(private)
CODE_ROLLBACK :: "rollback"

@(private)
FAILURE_NAMES := [Failure_Kind]string {
	.Error                       = "Error",
	.Critical                    = "CriticalError",
	.Timeout                     = "CriticalError",
	.Exhausted                   = "StepExhaustedError",
	.Rollback                    = "RollbackError",
	.Join                        = "JoinError",
	.Race                        = "RaceError",
	.History_Diverged            = "HistoryDivergedError",
	.Entry_In_Progress           = "EntryInProgressError",
	.Missing_Rollback_Checkpoint = "RollbackCheckpointError",
	.Storage                     = "Error",
	.Corrupt_History             = "Error",
}

@(private)
Body_Error_Kind :: enum {
	Plain,
	Critical,
	Rollback,
}

@(private)
body_error_kind :: proc(err: rivet.Error) -> Body_Error_Kind {
	remote, is_remote := err.(rivet.Remote_Error)
	if !is_remote || remote.group != ERROR_GROUP {
		return .Plain
	}
	switch remote.code {
	case CODE_CRITICAL:
		return .Critical
	case CODE_ROLLBACK:
		return .Rollback
	}
	return .Plain
}

@(private)
body_error_info :: proc(err: rivet.Error, allocator: runtime.Allocator) -> Error_Info {
	switch body_error_kind(err) {
	case .Critical:
		return {name = "CriticalError", message = err.(rivet.Remote_Error).message}
	case .Rollback:
		return {name = "RollbackError", message = err.(rivet.Remote_Error).message}
	case .Plain:
	}
	return {name = "Error", message = rivet.error_string(err, allocator)}
}

@(private)
info_text :: proc(info: Error_Info, allocator: runtime.Allocator) -> string {
	return strings.concatenate({info.name, ": ", info.message}, allocator)
}

@(private)
parse_info_text :: proc(text: Maybe(string)) -> Error_Info {
	value, present := text.?
	if !present || value == "" {
		return {name = "Error", message = "unknown error"}
	}
	colon := strings.index_byte(value, ':')
	if colon <= 0 {
		return {name = "Error", message = value}
	}
	return {name = value[:colon], message = strings.trim_left_space(value[colon + 1:])}
}

@(private)
diverged :: proc(format: string, args: ..any) -> Error {
	return Failure{kind = .History_Diverged, message = fmt.aprintf(format, ..args)}
}

@(private)
storage_failure :: proc(err: rivet.Error) -> Error {
	return Failure{kind = .Storage, message = rivet.error_string(err, context.allocator), cause = err}
}

@(private)
control_priority :: proc(err: Error) -> int {
	switch value in err {
	case Suspend:
		switch value.reason {
		case .Evicted:
			return 0
		case .Rollback_Stop:
			return 5
		case .Sleep, .Retry:
			return 7
		}
	case Failure:
		#partial switch value.kind {
		case .Storage, .Corrupt_History:
			return 1
		case .History_Diverged:
			return 2
		case .Entry_In_Progress:
			return 3
		case .Missing_Rollback_Checkpoint:
			return 4
		}
	}
	return 6
}

@(private)
is_control :: proc(err: Error) -> bool {
	switch value in err {
	case Suspend:
		return value.reason == .Evicted || value.reason == .Rollback_Stop
	case Failure:
		#partial switch value.kind {
		case .Storage, .Corrupt_History, .History_Diverged, .Entry_In_Progress, .Missing_Rollback_Checkpoint:
			return true
		}
	}
	return false
}

@(private)
pick_control :: proc(current: Error, candidate: Error) -> Error {
	if current == nil || control_priority(candidate) < control_priority(current) {
		return candidate
	}
	return current
}

@(private)
clone_error :: proc(err: Error, allocator: runtime.Allocator) -> Error {
	failure, is_failure := err.(Failure)
	if !is_failure {
		return err
	}
	failure.name = clone_string(failure.name, allocator)
	failure.message = clone_string(failure.message, allocator)
	failure.cause = clone_rivet_error(failure.cause, allocator)
	return failure
}
