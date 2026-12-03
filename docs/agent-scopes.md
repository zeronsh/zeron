# Agent scopes (Linux)

Every agent the engine starts runs in a systemd user scope of its own:
`app-zeron.slice/zeron-agent-<engine pid>-<n>.scope`. Code:
`crates/harness/src/process/scope.rs`, called from `registry::spawn`.

## Why

An agent and everything it starts (MCP servers, browsers, the `cargo` builds
it runs) used to live in the engine's cgroup, or in the app's when the app hosts
the engine. Under memory pressure systemd-oomd stops whole cgroups: on a 62 GiB
machine running ~15 agents that each built Rust in parallel, RAM and swap
filled, and oomd picked the engine's cgroup (the biggest swap user) three times
in a day. The engine, every chat and the app's engine connection died together,
and nothing said why.

In a scope of its own each agent is a candidate on its own. oomd stops the one
that used the memory; the engine survives, sees that agent's process end, and
the chat says so: `killed by signal 9: the system ran out of memory and
systemd-oomd stopped this agent's scope`.

## How

The move happens between fork and exec, so nothing the agent starts can begin
life in the engine's cgroup:

1. `arm` makes two close-on-exec pipes and a helper thread, and adds a
   `pre_exec` hook.
2. In the child, the hook raises `oom_score_adj` to 300, writes its pid to the
   first pipe and waits (at most 3 s) on the second. Only async-signal-safe
   calls.
3. The helper reads the pid and calls `StartTransientUnit` on the user manager
   through `busctl` (`PIDs=[pid]`, `Slice=app-zeron.slice`,
   `OOMPolicy=continue`), waits until `/proc/<pid>/cgroup` shows the scope, and
   lets the child go on to exec.

The pid, parent, death signal and process group are the engine's as before, so
the agent ledger, peer authorization and the leftover sweep are unchanged.

It never fails a spawn. No systemd user manager (the engine's cgroup isn't
under `user@<uid>.service`), no user bus, no `busctl`, a bus call that fails or
is slow, or `ZERON_AGENT_SCOPES=0`: the agent starts where it did before.
macOS and Windows are unchanged.

## Policy

- **`app-zeron.slice`** is a child of `app.slice`, where distributions that run
  systemd-oomd (Omarchy, Fedora, Ubuntu) set `ManagedOOMSwap=kill` and
  `ManagedOOMMemoryPressure=kill`, so each agent scope is covered.
- **`OOMPolicy=continue`**: when the kernel kills one process in a scope (a
  `rustc` past the slice's `MemoryMax`), systemd's default would stop the whole
  scope. With `continue` the agent sees its build fail and carries on.
  systemd-oomd still stops a scope as a whole.
- **`oom_score_adj` 300** for agents (the engine stays at 0): if the kernel's
  own OOM killer runs, an agent's process goes first. Not higher, so jobs an
  agent detaches on purpose with `systemd-run --user` (typically 200) still go
  before agents.
- **Slice limits, sized by headroom**, set with `SetUnitProperties` after a
  placement, at most once a minute (RAM and swap can change):
  - `MemoryHigh = max(RAM − 6 GiB, RAM / 2)`, only when there is swap. Without
    swap a finite `MemoryHigh` only stalls agents for hours and frees nothing.
  - `MemoryMax = max(RAM − 4 GiB, 3/4 RAM)`.
  - CPU isn't limited.
- **OOM attribution**: an agent scope that oomd stopped fails with
  `Result=oom-kill` and stays listed until reset. When an agent dies of
  `SIGKILL`, `take_oom_kill` looks for one such failed scope of this engine,
  resets it and reports it. Failed scopes of engines that are gone are reset by
  the leftover sweep at startup.

## Seeing it

```sh
systemctl --user list-units 'zeron-agent-*'
systemctl --user show app-zeron.slice -p MemoryCurrent -p MemoryHigh -p MemoryMax
systemd-cgls --user-unit app-zeron.slice
```

## Testing

`cargo test -p zeron-harness --lib -- process::scope` includes
`a_spawned_agent_gets_its_own_scope`, which spawns a real agent and checks that
it and its first child are in the new scope and that its `oom_score_adj` is
300. It skips itself without a systemd user manager (CI containers).

## Not done

Prior art: t3code puts agents in per-agent scopes the same way.

- A memory-pressure warning (PSI with hysteresis) in the UI that lists the
  heaviest agents with a Force stop (`cgroup.kill`).
- Holding back new agent spawns while pressure is severe.
- Spawning through a small helper process so the engine never forks.
- macOS and Windows containment (a Job Object per agent on Windows).
