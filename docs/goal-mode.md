# Goal mode

In a desktop chat, type `/goal` followed by an outcome and a way to check it. Keep
the chat's engine running. Every round uses the chat's selected agent and model.
The verifier runs in a separate child chat, so verification also uses tokens.

```text
/goal Fix the checkout crash and demonstrate it with a regression test
/goal --rounds 4 --tokens 60000 --seconds 900 Make the parser pass its fixture suite
```

Open the Goal tray above the composer to see the current round, elapsed time,
reported token use and verdicts. Open a verifier chat from a verdict to inspect
its evidence. The controls also work as commands.

| Command | Effect |
| --- | --- |
| `/goal` or `/goal status` | Inspect the current objective. |
| `/goal pause` | Prevent further rounds and cancel an outstanding verification. Use Stop to interrupt a running worker. |
| `/goal resume` | Continue a paused goal. After hitting a limit this explicitly grants a further allowance. |
| `/goal replace <objective>` | Supersede the goal and discard its outstanding verification. |
| `/goal clear` | Remove the goal. Existing transcript entries remain. |

The default limit is 25 rounds. Set a round limit from 1 through 200. The
optional token and time limits are positive integers. Limits are checked
between rounds and before starting another verifier. They cannot interrupt
an individual provider request at an exact token count. Token totals depend
on the provider's usage reports and include verifier tokens. A leading
`--` ends flag parsing. Indent a literal `/goal` to send it as ordinary text.

## Controller

The UI uses the existing session command ledger. The chat's host owns
`meta.goal` and publishes it on opening, reset and change. A clear has its
own delta flag. A host must advertise `goal-mode-v1`. Round prompts have
stable IDs and typed origins so the transcript can show compact markers.

The controller checks for work on document and session events. An inactive
chat returns before reading the transcript. A user message in the queue,
a running turn, a question or active subagents take priority. A worker
error, interruption, invalid verdict after bounded repairs, repeated
unproductive rounds or exhausted budget stops automatic continuation.
The host keeps a local index of running goals for recovery after a restart.

The verifier receives the objective and a bounded excerpt of the worker's
report. It requests plan mode, supervised access and a read-only sandbox.
It receives no Zeron or managed MCP grants. Provider enforcement of plan
mode and sandbox restrictions varies. The verifier returns a JSON verdict
in its final answer. Invalid replies have at most three repair attempts
within the verifier timeout. A stale result cannot advance a replaced goal.

This implementation adapts the controller and protocol from
[PR #708](https://github.com/zeronsh/zeron/pull/708) to the current engine and
desktop, following [issue #1300](https://github.com/zeronsh/zeron/issues/1300).
