-- A short chat with one very tall reply (chat_fixture's `tall_reply`):
-- a short prompt and a single reply made of a collapsed tool group and a
-- long markdown report with three wide wrapping tables and lists. Used to
-- verify scrolling up from the end when earlier blocks remount.

local PROMPT = "Audit the runtime dependency tree for the worker service and estimate how much memory a native rewrite would save."

local REPLY = [==[Checked the workspace dependency graph on the latest revision (`a1b2c3d4e5` -> `f6e7d8c9b0`, `perf: coalesce batch queries and trim startup work`).

---

### 1. Dependency layers in `worker-service`

There are **three distinct layers**, because [Dockerfile](file:///workspace/packages/worker-service/Dockerfile#L33) packages the full workspace closure, while deployed production hosts only execute the five entrypoints tracked by [entrypoint-manifest.mjs](file:///workspace/packages/worker-service/scripts/entrypoint-manifest.mjs#L15-L21) and [runtime-allowlist.json](file:///workspace/packages/worker-service/runtime-allowlist.json):

| Layer | Workspace pkgs | Packages (single-arch Linux) | Disk size (after image prune) |
|---|---:|---:|---:|
| **Direct in [package.json](file:///workspace/packages/worker-service/package.json#L61-L90)** | 11 | 17 direct | — |
| **Actual Host Graph** (`server.ts`, `worker.ts`, `workflows.ts`, `tracing.ts`, `bootstrap.ts`) | 18 (422 files, ~73k LOC) | 35 direct -> **358 transitive** (357 req) | **~229 MiB** |
| **Full production deploy in container image** | 40 | **925 transitive** (981 lockfile snapshots) | **~667 MiB** (+ **102 MiB** runtime binary + base OS) |

#### A. What the Host Graph actually imports (35 direct packages -> 358 transitive, ~229 MiB)
- **Workflow runtime (5 direct -> 229 pkgs in the worker SDK alone):** core worker, client, activity, workflow, and shared codec packages make up the largest single share:
  - Native bridge library — **already a compiled native binary** wrapped behind a binding layer (**147.6 MiB** raw across five targets, pruned in the image to **27.0 MiB** for `aarch64-linux` plus wrapper = **37.1 MiB**).
  - Bundler + minifier + transpiler stack (**38.4 MiB** combined) bundled inside the worker purely to compile workflow definitions at startup.
  - Reactive streams (**3.9 MiB**), **two** copies of protobuf codecs (**6.3 MiB**), and gRPC transport (**2.1 MiB**).
- **Core framework and schema validation:** typed effect runtime (**38.0 MiB** on disk even after type definitions are stripped), schema validator (**5.2 MiB**), and HTTP router.
- **Cloud SDK clients (10 direct):** object storage, container orchestration, metrics, key management, secrets manager, request presigner, credential providers, request signer, and hashing helpers.
- **Storage and cache:** two separate cache clients pulled from different workspace packages, SQL query builder (**7.8 MiB**) plus HTTP driver and connection pool, plus ID generators.
- **Observability and config:** error reporter (pulling core + semantic conventions + 40 transitive packages), analytics client, environment validator, and OIDC token helpers.
- **Unexpected heavy pulls inside the host graph:**
  - Embedded script sandbox (~10 MiB including WASM payload) pulled by [replay-service.ts](file:///workspace/packages/worker-service/src/replay-service.ts#L9) to deterministically replay user-defined workflow scripts.
  - CRDT state sync library (**2.1 MiB**) pulled purely because [packages/store/src/index.ts](file:///workspace/packages/store/src/index.ts#L7) barrel-re-exports its state module.
  - RPC router package pulled transitively through an audit middleware helper.

#### B. Unused bloat shipped in the container image (~438 MiB)
- **4 of the 17 direct dependencies** in [packages/worker-service/package.json](file:///workspace/packages/worker-service/package.json#L61-L90) are never imported by deployed hosts: an editor model package (zero imports anywhere), a local HTTP adapter (used only in integration tests), a script runner (31 transitive packages used only by CLI scripts), and an evaluation SDK (183 packages, 13.3 MiB, only loaded in local workspace mode via [local-runner.ts](file:///workspace/packages/worker-service/src/local-runner.ts#L10-L11)).
- Because the manifest depends on shared runtime packages, the image ships **~438 MiB of packages the host never executes in production**, including media transcoders (75 MiB), PDF parsers (38 MiB), language detection tables (33 MiB), native canvas bindings (32 MiB), spreadsheet writers (21 MiB), document utilities (30 MiB), two copies of a code formatter (17.5 MiB), and CSS/JS bundlers (20.6 MiB).

---

### 2. How much lighter could it be in a compiled native language?

First, note the **two-tier memory layout** in [service-limits.yaml](file:///workspace/infra/service-limits.yaml#L35-L40) (**4 vCPU / 8 GiB RAM container**) and [memory-budget.ts](file:///workspace/packages/worker-service/src/memory-budget.ts#L7-L9):
1. **The Service Host** (HTTP server process + workflow worker process): reserved **`1 GiB`** (`HOST_RESERVE_BYTES`); measured at **444-601 MiB RSS** for the worker alone in [perf-notes.md](file:///workspace/packages/worker-service/scripts/perf-notes.md#L17-L23), plus **2.2-2.4 s** cold startup (largely bundling workflow code at boot).
2. **The Spawned Worker Children** (`child-runner.mjs` bundles): each sits at **0.8-1.3 GiB RSS** (budgeted at **`1.5 GiB`** each). On an 8 GiB task, `floor((8 - 1) / 1.5) = 4` shared children fit (32 concurrent sessions per replica).

#### Scope A: Rewrite **only the Service Host** (keep scripted child bundles)
| Metric | Current (Scripted Host) | Native Host (Rust / Zig / C++) | Reduction |
|---|---:|---:|---|
| **Host RAM (HTTP + Worker)** | ~550-900 MiB (1 GiB reserved; 2 procs) | **~15-45 MiB** (1 multi-threaded binary) | **~15-30x lighter** (reclaims ~0.9 GiB/task) |
| **Cold start** | ~2.2-2.4 s (bundle + module load) | **~20-50 ms** | **~50-100x faster** |
| **Host binary / code footprint** | ~667 MiB packages + 102 MiB runtime | **~20-35 MiB** binary (still need 102 MiB runtime in image to spawn child bundles -> ~140-180 MiB total vs ~850+ MiB) | **~4.5-6x smaller image** |
| **Total 8 GiB container impact** | 4 child workers fit (`floor(7/1.5)`) | **5 child workers fit** (`floor(7.9/1.5)`) | **+25% concurrency/replica** (32 -> 40 slots), or ~15% lower fleet RAM |
| **SSE / cache / event-loop latency** | Single-threaded event loop + request queue contention ([health-check.ts](file:///workspace/packages/worker-service/src/health-check.ts)) | True multi-threaded async I/O, zero GC pauses, no HTTP-to-Worker IPC hop, native C sandbox (~1-2 MiB vs 10 MiB WASM) | Eliminates host-side tail-latency spikes |

> **Key catch:** Under load, **80-90% of steady-state container memory is the child workers**, not the service host. A native host is a ~20x win on host overhead, image size, startup, and I/O tail latency, but only ~15-25% on total container RAM unless the child workers are also slimmed down.

#### Scope B: Rewrite **Host + Child Runtime**
- Dropping the scripted child workers too would take per-replica RAM from **8 GiB for ~32 sessions** down to **~100-300 MiB for hundreds of concurrent streaming sessions** (**10-25x** fleet memory reduction) and image size to **~30-50 MiB** (no script runtime at all).
- **Cost:** the child runtime is ~15.8k LOC, and the shared orchestration modules are **~166k LOC across 784 files** tightly coupled to shared schemas and document tools — a much larger effort than the ~35.6k LOC host.

---

### 3. Language trade-offs for this host

The single biggest technical constraint is the **workflow engine** — the scripted worker already wraps a native Rust core library behind its FFI bridge.

| Dimension | **Rust** | **Zig** | **C++** |
|---|---|---|---|
| **Workflow SDK** | **Native** (links core directly in-process — no FFI bridge, no startup bundler, no extra isolate) | **FFI only.** Must bind the core library over C FFI (pulling in the ~27 MiB native lib anyway) and write a deterministic replay coroutine layer | **FFI only.** Same C-FFI problem plus manual memory management for async replay state |
| **Embedded script replay** | Native C sandbox wrapper (~1-2 MiB) | Direct `@cImport` of C sandbox (~1-2 MiB) | Direct C/C++ linkage (~1-2 MiB) |
| **Cloud and network stack** (HTTP/2 SSE, cache auth signing, HTTP SQL, cloud SDKs, telemetry, error reporting) | Mature crates for every layer (async runtime, HTTP/2, cache, cloud clients, telemetry) | Great stdlib and allocators, smallest raw binary (~5-15 MiB without core), but most cloud signing, telemetry, and HTTP/2 plumbing must be maintained in-house | Broad ecosystem, but build tooling and async HTTP/2 + cloud SDK integration carry higher maintenance cost |
| **Expected binary / RSS** | ~25-35 MiB binary / ~20-45 MiB RSS | ~30-40 MiB binary (if linking core) / ~15-30 MiB RSS | Similar to Rust/Zig if linking core, higher maintenance cost |

**Verdict:**
- If you rewrite the host in a systems language, **Rust is the most pragmatic choice** because the workflow core is already Rust and already ships inside the container. Cut a new host protocol version and migrate sessions cleanly rather than trying to replay scripted histories on a native worker.
- **Quick wins before any rewrite:** you can shave **~480+ MiB off the container image** and **~2 s off cold start** right now by:
  1. **Pre-bundling the workflow bundle at image build time** and dropping the bundler/minifier toolchain from the runtime image.
  2. **Bundling `server.ts` and `worker.ts`** (or splitting host-only dependencies) so the deployed image stops shipping ~438 MiB of unused media, PDF, canvas, spreadsheet, and test packages.
  3. **Dropping the CRDT sync module** from the host graph by importing narrow modules instead of [packages/store/src/index.ts](file:///workspace/packages/store/src/index.ts), and unifying the two cache clients onto one.]==]

local function work(n: number): any
	local tools = {}
	for k = 1, n do
		local read = k % 3 ~= 0
		table.insert(tools, {
			id = `tr.{k}`,
			kind = if read then "read" else "exec",
			verb = if read then "Read" else "Ran",
			target = if read then `/workspace/packages/worker-service/src/module-{k}.ts` else `python3 - << 'EOF' import os, re, json ({k})`,
		})
	end
	return { id = "g:tr", kind = "tools", summary = `Read {n} files · ran {n // 3} commands`, tools = tools }
end

local function chat(): { any }
	return {
		{ id = "tr-prompt", role = "user", text = PROMPT, at = "Nov 25, 10:55 PM", copy = PROMPT },
		{
			id = "tr-reply",
			role = "assistant",
			text = REPLY,
			model = "Opus",
			at = "Nov 25, 10:55 PM",
			copy = REPLY,
			blocks = { work(47), { id = "a", kind = "text", text = REPLY } },
		},
	}
end

return { chat = chat }
