package interface

import "core:sys/linux"

PR_SET_PDEATHSIG :: 1

ends_with_parent :: proc() {
	_ = linux.prctl(PR_SET_PDEATHSIG, uint(linux.Signal.SIGTERM), 0, 0, 0)
}
