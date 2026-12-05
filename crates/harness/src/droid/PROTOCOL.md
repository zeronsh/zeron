# Factory Droid native protocol

Coding turns and title inference were first observed with `droid 1.10.0`
and `@factory/droid-sdk 0.11.0`. Credential-free startup, catalog, load,
MCP registration, and title hook probes ran on `droid 1.27.0`.
`tests/fixtures/droid_rpc.rs` covers the adapter's wire handling.

## Transport

`droid exec --input-format stream-jsonrpc --output-format stream-jsonrpc` in
the project's cwd: newline-delimited JSON-RPC 2.0 with string ids,
`type: request|response|notification`, and `factoryApiVersion: "1.0.0"` on
every outgoing frame (the SDK's legacy API version, not the CLI's
`factoryProtocolVersion`). `FACTORY_DROID_AUTO_UPDATE_ENABLED=false` keeps
the CLI from updating itself under a session.

Droid 1.27.0 returned both `factoryApiVersion: "1.0.0"` and
`factoryProtocolVersion: "1.394.0"`. The latter is not sent as the outgoing
API version. `droid exec --help` marks session flags such as `--model`,
`--auto`, `--use-spec`, and `--only-tools` as ineffective in `stream-jsonrpc`.
Set session policy over RPC. A process setting such as the `--settings` file
is separate.

## Sessions and settings

`droid.list_models {}` needs no session. `droid.initialize_session
{machineId: "default", cwd, toolExecutionMode: "direct_only"}` returns
`sessionId` and the effective `settings`. `droid.load_session {sessionId,
toolExecutionMode}` restores cwd and settings and returns no `sessionId`: keep
the saved id and check the returned cwd. A nonexistent id returns exactly
`{"code":-32004,"message":"Session not found"}`, the only load failure that
starts a fresh session.

`direct_only` exposes tools directly instead of only through Script. It is a
startup setting: `update_session_settings` silently ignores it, so it is
checked when the session opens.

`droid.update_session_settings` accepts `modelId`, `reasoningEffort`,
`specModeModelId`, `specModeReasoningEffort`, `interactionMode` and
`autonomyLevel`. Its `{}` response is only an ACK, and several uncorrelated,
sometimes partial `settings_updated` notifications precede the final
`settings_updated {requestId, settings}`. Only that one is authoritative, and
every requested value must match it before a prompt is sent.

Plan is `spec`, otherwise `auto`. Supervised is `off`, Auto-accept edits
`medium`, Full access (and legacy auto_approve) `high`. Medium is broader than
Zeron's label: Droid also runs medium-risk reversible local commands
unprompted. Zeron's separate reviewer-backed Auto mode is unsupported and
falls back to Supervised at the adapter. The `auto` model requires effort `none`.

The host uses the same effective access when it prepares the MCP grant. A
change in legacy MCP access starts a new process after outstanding work ends.
The old grant is retired first. The RPC rejects `modelId: "default"` on 1.27.0.
Zeron keeps the default from fresh initialization separate from active settings.
On restore the coding process uses the loaded settings and model catalog.
The first turn that requests the vendor default or needs an omitted reasoning
ladder starts a separate no-tools probe. Its working directory is temporary,
it receives no coding grant, and user, project, and plugin hooks are disabled.
Organization hooks may still run, and the probe session can persist in Factory
history. Zeron retains the loaded ladders and caches the probe result or
failure for the running session.

## Zeron tools

Coding sessions receive the engine-owned `ZERON_RUN_FILE` when available.
The adapter prepends host instructions to the first eligible prompt, without
changing a native slash command. It records delivery by provider session ID
after the matching `create_message` receipt, not after the RPC ACK. A fresh
replacement or a different instruction digest requires delivery again.

For stdio fallback or host-provided stdio servers, startup passes `mcpServers`
and `blockOnMcpLoad: true`. The engine can supply a stdio proxy for its HTTP
endpoint. An HTTP-only descriptor is rejected rather than treated as stdio.
On 1.27.0, the registered test server appeared on create and reload. Its
catalog used `id: "mcp_external_server_marker_tool"` and
`llmId: "external_server___marker_tool"` for the same tool. The adapter maps
the catalogued alias to the same transcript tool. The probe did not exercise
an authenticated MCP tool call.

Optional alias discovery also runs when Droid loads only its own MCP servers.
An unknown internal MCP ID triggers a bounded catalog refresh. Failure to
discover optional aliases does not replace the fail-closed catalog checks for
restricted or title sessions.

## Turns

`droid.add_user_message {text, imagePaths?}` ACKs with `{}` before the turn
runs. Events arrive as `droid.session_notification {sessionId?,
notification}`:

- `assistant_text_delta` and `thinking_text_delta {textDelta}`.
- `tool_call {toolUse: {id, name, input}}`, first with empty input and again
  once it is known; `tool_result {toolUseId, content, isError}`.
- `session_token_usage_changed {tokenUsage}`, cumulative for the session.
- `create_message {requestId, message: {id, role: "user"}}`: the receipt for
  a consumed message. The turn's first message id is its `turnId`; a message
  sent mid-turn is consumed at a step boundary, has its own id, and completes
  under the original turn.
- `queued_messages_discarded`: messages that were not delivered, named by
  `drainedRequestIds`, else `messages[].requestId`, else `requestId`.
  Zeron rejects the matching routed messages without rotating the reply or
  retrying them. Late rejections release a terminal turn once the last delivery
  is rejected. Both Stop signals can cancel a pending settings or tool check
  without submitting the prompt, and Zeron retires that process.
- `agent_turn_completed {turnId, reason}`: the only end of a turn
  (`completed`, `cancelled`, or an error). Neither the ACK nor
  `droid_working_state_changed` is one.

## Server requests

`droid.request_permission {toolUses, options}`: each `toolUses` element holds
`toolUse`, `confirmationType` and `details` (a Spec plan is in `details`).
ExitSpecMode offers `proceed_once`, `proceed_auto_run_low|medium|high`,
new-session variants and `cancel`. Reply `{selectedOption}` with an offered
option; `cancel` ends the turn as cancelled.

`droid.ask_user {toolCallId, questions: [{index, topic, question, options,
multiSelect?}]}` is answered `{answers: [{index, question, answer}]}`, with
multi-select labels joined by commas, or `{cancelled: true, answers: []}`,
which also cancels the turn.

## Subagents

A Task call's result acknowledges launch, not completion. The parent session
then reports `child_session_available {childSessionId, toolUseId,
description}` and `child_session_settled {childSessionId, status}`; either
may repeat, and a status other than `completed` or `cancelled` is a failure.
A child may outlive the parent's turn.

When the engine disables native subagents, coding startup and restore pass
`disabledToolIds: ["Task", "TaskOutput", "TaskStop", "SpawnAgent"]`. Droid
1.27.0 disabled those entries and left Read and Execute usable in a clean
home. The adapter checks the effective tool catalog before a restricted
prompt. This is not an isolation guarantee for user, project, plugin, or
organization MCP servers, and Droid does not offer Only Zeron's MCP servers.

No child event stream arrives over exec. Droid writes each child's history to
`<home>/.factory/sessions/<cwd encoding>/<child UUID>.jsonl`, `<home>` being
`FACTORY_HOME_OVERRIDE` or the user's home, and the cwd possibly a child
worktree's. Its first record, `session_start {id, callingSessionId,
callingToolUseId}`, binds it to the parent and Task call; `message` records
`{id, message: {role, content}}` follow and can repeat. The file can gain its
last lines after settlement.

The reader pins a regular-file handle and bounds each read and partial line.
It checks the header again after replacement or truncation before emitting
more transcript records.

`tool_progress_update {toolName: "TaskOutput", update: {type,
subagentSessionId, ...}}` arrives only while the parent reads the child's
output: cumulative `message` snapshots, and `tool_call`/`tool_result` updates
with no tool-use id. It is the fallback transcript when no history is found.

## Title sessions

A title is a fresh session initialized with:

```json
{
  "systemPrompt": "<TITLE_INSTRUCTIONS>",
  "disableBuiltinSkills": true,
  "autoRejectPermissionRequests": true,
  "privacyLevel": "private",
  "restrictToolIds": ["__no-tools__"],
  "autonomyLevel": "off",
  "interactionMode": "auto",
  "blockOnStartupLoad": true,
  "blockOnMcpLoad": true
}
```

A string `systemPrompt` replaces the coding prompt (the `{append}` preset form
extends it) and is echoed in `settings`. `__no-tools__` is the CLI's own
empty-intersection selector, not a documented guarantee, and initialization
does not report the resulting tool set: after the settings barrier,
`droid.list_tools {}` must list every tool with `currentlyAllowed: false`.
Empty `restrictToolIds`, `enabledToolIds` or `disabledToolIds`, and
`disabledToolIds: ["*"]`, each left tools allowed, and globally configured MCP
servers still load, so that check is the isolation boundary.

`privacyLevel: "private"` is accepted but not echoed. Title sessions persist
under `~/.factory/sessions` and may sync to Factory history.

Only title processes get a temporary `--settings` file containing
`{"hooks":{"hooksDisabled":true}}`. On Droid 1.27.0, a project
`UserPromptSubmit` canary ran in the control process and did not run with
this setting. Factory documents that organization-managed hooks can still
run. Coding processes do not receive the title settings file.
