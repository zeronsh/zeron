#!/bin/sh

emit() { printf '%s\n' "$1"; }
rid() { printf '%s' "$1" | sed 's/.*"id":\([0-9]*\).*/\1/'; }
has() { case "$1" in *"$2"*) return 0 ;; *) return 1 ;; esac; }

fail_turn() {
  emit "{\"id\":$1,\"result\":{\"turn\":{\"id\":\"t-bad\"}}}"
  emit "{\"method\":\"turn/failed\",\"params\":{\"turn\":{\"id\":\"t-bad\",\"error\":{\"message\":\"$2\"}}}}"
}

[ -n "$FAKE_LAUNCH_LOG" ] && echo "launch $$" >> "$FAKE_LAUNCH_LOG"

read -r line || exit 1
has "$line" '"method":"initialize"' || exit 1
has "$line" '"experimentalApi":true' || exit 1
has "$line" '"name":"zeron-native"' || exit 1
if [ -n "$FAKE_CODEX_REJECT_OPT_OUT" ] && has "$line" 'optOutNotificationMethods'; then
  emit "{\"id\":$(rid "$line"),\"error\":{\"code\":-32602,\"message\":\"unknown field optOutNotificationMethods\"}}"
  read -r line || exit 1
  has "$line" '"method":"initialize"' || exit 1
  has "$line" 'optOutNotificationMethods' && exit 7
fi
init_line="$line"
emit "{\"id\":$(rid "$line"),\"result\":{\"userAgent\":\"fake-codex\"}}"

read -r line || exit 1
has "$line" '"method":"initialized"' || exit 1

read -r line || exit 1
if has "$line" '"method":"account/read"'; then
  emit "{\"id\":$(rid "$line"),\"result\":{\"account\":null,\"requiresOpenaiAuth\":false}}"
  read -r line || exit 1
fi
if has "$line" '"method":"config/read"'; then
  emit "{\"id\":$(rid "$line"),\"result\":{\"config\":{\"mcp_servers\":{\"test\":{\"enabled\":true}}}}}"
  read -r line || exit 1
fi
if has "$line" '"method":"plugin/installed"'; then
  emit "{\"id\":$(rid "$line"),\"result\":{\"marketplaces\":[]}}"
  read -r line || exit 1
fi
thread_line="$line"
if has "$line" 'crash-on-thread-start'; then
  echo 'thread 1 panicked at config.rs: bad toml in mcp_servers' >&2
  exit 3
fi
if has "$line" '"method":"skills/list"'; then
  emit "{\"id\":$(rid "$line"),\"result\":{\"data\":[{\"cwd\":\"/w\",\"skills\":[{\"name\":\"imagegen\",\"path\":\"/skills/imagegen/SKILL.md\",\"description\":\"Model-facing paragraph about images.\",\"interface\":{\"displayName\":\"Image Gen\",\"shortDescription\":\"Generate or edit images\"}},{\"name\":\"bare\",\"path\":\"/skills/bare/SKILL.md\",\"description\":\"No interface block\"}]},{\"cwd\":\"/x\",\"skills\":[{\"name\":\"imagegen\",\"path\":\"/skills/imagegen/SKILL.md\",\"description\":\"dupe\",\"interface\":{\"shortDescription\":\"dupe\"}}]}]}}"
  exec sleep 30
fi
if has "$line" '"method":"model/list"'; then
  has "$line" '"includeHidden":false' || exit 1
  has "$line" '"limit":20' || exit 1
  emit "{\"id\":$(rid "$line"),\"result\":{\"data\":[{\"id\":\"gpt-5.6-terra\",\"model\":\"gpt-5.6-terra\",\"displayName\":\"GPT-5.6-Terra\",\"description\":\"Balanced agentic coding model for everyday work.\",\"hidden\":false,\"supportedReasoningEfforts\":[{\"reasoningEffort\":\"low\"},{\"reasoningEffort\":\"high\"}],\"additionalSpeedTiers\":[],\"serviceTiers\":[],\"defaultServiceTier\":null,\"isDefault\":false},{\"id\":\"gpt-6-astra\",\"model\":\"gpt-6-astra\",\"displayName\":\"GPT-6-Astra\",\"description\":\"Our most capable model for complex, demanding work.\",\"hidden\":false,\"supportedReasoningEfforts\":[{\"reasoningEffort\":\"low\"},{\"reasoningEffort\":\"medium\"},{\"reasoningEffort\":\"high\"},{\"reasoningEffort\":\"xhigh\"},{\"reasoningEffort\":\"max\"},{\"reasoningEffort\":\"ultra\"}],\"additionalSpeedTiers\":[\"fast\"],\"serviceTiers\":[{\"id\":\"priority\",\"name\":\"Fast\"}],\"defaultServiceTier\":null,\"isDefault\":true}],\"nextCursor\":\"page-2\"}}"
  read -r line || exit 1
  has "$line" '"method":"model/list"' || exit 1
  has "$line" '"cursor":"page-2"' || exit 1
  emit "{\"id\":$(rid "$line"),\"result\":{\"data\":[{\"id\":\"gpt-5.6-sol\",\"model\":\"gpt-5.6-sol\",\"displayName\":\"GPT-5.6-Sol\",\"description\":\"Reliable agentic workhorse for everyday tasks.\",\"hidden\":false,\"supportedReasoningEfforts\":[{\"reasoningEffort\":\"low\"},{\"reasoningEffort\":\"ultra\"}],\"additionalSpeedTiers\":[],\"serviceTiers\":[],\"defaultServiceTier\":null,\"isDefault\":false}],\"nextCursor\":null}}"
  exec sleep 30
fi
if has "$line" '"method":"thread/resume"'; then
  if has "$line" '"threadId":"resume-with-child-v1"'; then
    emit "{\"id\":$(rid "$line"),\"result\":{\"thread\":{\"id\":\"th-resumed\",\"turns\":[{\"items\":[{\"type\":\"collabAgentToolCall\",\"id\":\"spawn-alpha\",\"tool\":\"spawnAgent\",\"status\":\"completed\",\"receiverThreadIds\":[\"child-alpha\"]}]}]}}}"
  elif has "$line" '"threadId":"resume-with-child-v2"'; then
    emit "{\"id\":$(rid "$line"),\"result\":{\"thread\":{\"id\":\"th-resumed\",\"turns\":[{\"items\":[{\"type\":\"subAgentActivity\",\"id\":\"spawn-alpha\",\"kind\":\"started\",\"agentThreadId\":\"child-alpha\",\"agentPath\":\"/root/alpha\"},{\"type\":\"subAgentActivity\",\"id\":\"subagent-completed-old\",\"kind\":\"completed\",\"agentThreadId\":\"child-alpha\",\"agentPath\":\"/root/alpha\"}]}]}}}"
  elif has "$line" '"threadId":"resume-fail"'; then
    emit "{\"id\":$(rid "$line"),\"error\":{\"code\":-32600,\"message\":\"no rollout found for thread id resume-fail\"}}"
    read -r line || exit 1
    has "$line" '"method":"thread/start"' || exit 1
    emit "{\"id\":$(rid "$line"),\"result\":{\"thread\":{\"id\":\"th-fresh\"}}}"
  elif has "$line" '"threadId":"resume-empty"'; then
    emit "{\"id\":$(rid "$line"),\"error\":{\"code\":-32603,\"message\":\"failed to read thread: thread-store internal error: failed to read session metadata /h/sessions/2026/10/23/rollout-2026-10-23T10-00-00-resume-empty.jsonl: rollout at /h/sessions/2026/10/23/rollout-2026-10-23T10-00-00-resume-empty.jsonl is empty\"}}"
    read -r line || exit 1
    has "$line" '"method":"thread/start"' || exit 1
    emit "{\"id\":$(rid "$line"),\"result\":{\"thread\":{\"id\":\"th-fresh\"}}}"
  elif has "$line" '"threadId":"resume-archived"'; then
    emit "{\"id\":$(rid "$line"),\"error\":{\"code\":-32600,\"message\":\"session resume-archived is archived. Run \`codex unarchive resume-archived\` to unarchive it first.\"}}"
    read -r line || exit 1
    has "$line" '"method":"thread/unarchive"' && has "$line" '"threadId":"resume-archived"' || exit 1
    emit "{\"id\":$(rid "$line"),\"result\":{\"thread\":{\"id\":\"resume-archived\"}}}"
    read -r line || exit 1
    has "$line" '"method":"thread/resume"' || exit 1
    emit "{\"id\":$(rid "$line"),\"result\":{\"thread\":{\"id\":\"th-unarchived\"}}}"
  elif has "$line" '"threadId":"resume-in-plan"'; then
    emit "{\"id\":$(rid "$line"),\"result\":{\"thread\":{\"id\":\"th-resumed\"},\"model\":\"gpt-resumed\",\"reasoningEffort\":\"medium\",\"collaborationMode\":{\"mode\":\"plan\",\"settings\":{\"model\":\"gpt-resumed\",\"reasoning_effort\":\"medium\",\"developer_instructions\":\"# Plan Mode\"}}}}"
  elif has "$line" '"threadId":"resume-broken"'; then
    emit "{\"id\":$(rid "$line"),\"error\":{\"code\":-32603,\"message\":\"failed to load configuration\"}}"
    while read -r line; do
      has "$line" '"method":"thread/start"' && emit "{\"id\":$(rid "$line"),\"result\":{\"thread\":{\"id\":\"th-wrongly-fresh\"}}}"
    done
    exit 0
  else
    emit "{\"id\":$(rid "$line"),\"result\":{\"thread\":{\"id\":\"th-resumed\"}}}"
  fi
elif has "$line" '"method":"thread/start"'; then
  emit "{\"id\":$(rid "$line"),\"result\":{\"thread\":{\"id\":\"th-1\"}}}"
else
  exit 1
fi

read -r turnline || exit 1
tid=$(rid "$turnline")

if has "$turnline" '"method":"thread/compact/start"'; then
  emit "{\"id\":$tid,\"result\":{}}"
  emit '{"method":"turn/started","params":{"turn":{"id":"native-1"}}}'
  emit '{"method":"item/completed","params":{"item":{"id":"compact-1","type":"contextCompaction"}}}'
  emit '{"method":"turn/completed","params":{"turn":{"id":"native-1","status":"completed"}}}'
  exec sleep 30
fi
if has "$turnline" '"method":"review/start"'; then
  has "$turnline" '"delivery":"inline"' || exit 1
  emit "{\"id\":$tid,\"result\":{\"turn\":{\"id\":\"native-1\"}}}"
  emit '{"method":"item/completed","params":{"item":{"id":"review-1","type":"exitedReviewMode","review":"Review fixture result"}}}'
  emit '{"method":"turn/completed","params":{"turn":{"id":"native-1","status":"completed"}}}'
  exec sleep 30
fi

case "$turnline" in
*scenario:native-skills*)
  for want in '"type":"skill"' '"path":"/repo/a b/SKILL.md"' '[lib.rs](src/lib.rs)'; do
    has "$turnline" "$want" || { fail_turn "$tid" "initial native skill or file path missing"; exit 0; }
  done
  if has "$turnline" 'zeron-invoke:' || has "$turnline" 'zeron-file:'; then
    fail_turn "$tid" "private chip URI leaked"; exit 0
  fi
  emit "{\"id\":$tid,\"result\":{\"turn\":{\"id\":\"t-1\"}}}"
  emit '{"method":"turn/started","params":{"turn":{"id":"t-1"}}}'
  read -r steerline || exit 1
  sid=$(rid "$steerline")
  for want in '"method":"turn/steer"' '"type":"skill"' '"path":"/repo/other/SKILL.md"'; do
    has "$steerline" "$want" || { fail_turn "$sid" "steered native skill missing"; exit 0; }
  done
  emit "{\"id\":$sid,\"result\":{}}"
  emit '{"method":"item/agentMessage/delta","params":{"delta":"native skills accepted"}}'
  emit '{"method":"turn/completed","params":{"turn":{"id":"t-1","status":"completed"}}}'
  ;;

*scenario:native-queue-order*)
  emit "{\"id\":$tid,\"result\":{\"turn\":{\"id\":\"t-1\"}}}"
  emit '{"method":"turn/started","params":{"turn":{"id":"t-1"}}}'
  emit '{"method":"item/agentMessage/delta","params":{"delta":"working"}}'
  sleep 0.1
  emit '{"method":"turn/completed","params":{"turn":{"id":"t-1","status":"completed"}}}'
  read -r next || exit 1
  has "$next" '"method":"review/start"' || { fail_turn "$(rid "$next")" "followup overtook queued review"; exit 0; }
  emit "{\"id\":$(rid "$next"),\"result\":{\"turn\":{\"id\":\"t-2\"}}}"
  emit '{"method":"item/completed","params":{"item":{"id":"review-2","type":"exitedReviewMode","review":"Queued review result"}}}'
  emit '{"method":"turn/completed","params":{"turn":{"id":"t-2","status":"completed"}}}'
  read -r next || exit 1
  has "$next" '"method":"turn/start"' && has "$next" 'Follow up after review' || { fail_turn "$(rid "$next")" "followup was lost"; exit 0; }
  emit "{\"id\":$(rid "$next"),\"result\":{\"turn\":{\"id\":\"t-3\"}}}"
  emit '{"method":"item/agentMessage/delta","params":{"delta":"followup"}}'
  emit '{"method":"turn/completed","params":{"turn":{"id":"t-3","status":"completed"}}}'
  ;;

*scenario:native-queue*)
  emit "{\"id\":$tid,\"result\":{\"turn\":{\"id\":\"t-1\"}}}"
  emit '{"method":"turn/started","params":{"turn":{"id":"t-1"}}}'
  emit '{"method":"item/agentMessage/delta","params":{"delta":"working"}}'
  sleep 0.1
  emit '{"method":"turn/completed","params":{"turn":{"id":"t-1","status":"completed"}}}'
  read -r next || exit 1
  has "$next" '"method":"review/start"' || { fail_turn "$(rid "$next")" "native command was sent as prompt text"; exit 0; }
  emit "{\"id\":$(rid "$next"),\"result\":{\"turn\":{\"id\":\"t-2\"}}}"
  emit '{"method":"item/completed","params":{"item":{"id":"review-2","type":"exitedReviewMode","review":"Queued review result"}}}'
  emit '{"method":"turn/completed","params":{"turn":{"id":"t-2","status":"completed"}}}'
  ;;


*scenario:lease-shutdown*)
  trap '' TERM
  printf '%s\n' "$$" > lease-child.pid
  emit "{\"id\":$tid,\"result\":{\"turn\":{\"id\":\"t-1\"}}}"
  emit '{"method":"turn/completed","params":{"threadId":"th-1","turn":{"id":"t-1","status":"completed"}}}'
  exec sleep 30
  ;;

*scenario:image-*)
  emit "{\"id\":$tid,\"result\":{\"turn\":{\"id\":\"t-1\"}}}"
  emit '{"method":"item/started","params":{"threadId":"th-1","item":{"id":"image-1","type":"imageGeneration","status":"in_progress","result":""}}}'
  if has "$turnline" 'scenario:image-success'; then
    emit '{"method":"item/completed","params":{"threadId":"th-1","item":{"id":"image-1","type":"imageGeneration","status":"completed","result":"INLINE_IMAGE_SENTINEL","savedPath":"/codex/generated_images/goblin.png"}}}'
  elif has "$turnline" 'scenario:image-failure'; then
    emit '{"method":"item/completed","params":{"threadId":"th-1","item":{"id":"image-1","type":"imageGeneration","status":"failed","result":"INLINE_IMAGE_SENTINEL","failure":{"type":"usageLimitExceeded"}}}}'
  else
    emit '{"method":"item/completed","params":{"threadId":"th-1","item":{"id":"image-1","type":"imageGeneration","status":"completed","result":"INLINE_IMAGE_SENTINEL"}}}'
  fi
  emit '{"method":"turn/completed","params":{"threadId":"th-1","turn":{"id":"t-1","status":"completed"}}}'
  ;;

*scenario:view-image*)
  emit "{\"id\":$tid,\"result\":{\"turn\":{\"id\":\"t-1\"}}}"
  emit '{"method":"item/started","params":{"item":{"type":"imageView","id":"exec-view-1","path":"/Users/me/Documents/Codex/mockup.png"},"threadId":"th-1","turnId":"t-1","startedAtMs":1792848136768},"emittedAtMs":1792848136769}'
  emit '{"method":"item/completed","params":{"item":{"type":"imageView","id":"exec-view-1","path":"/Users/me/Documents/Codex/mockup.png"},"threadId":"th-1","turnId":"t-1","completedAtMs":1792848136769},"emittedAtMs":1792848136772}'
  emit '{"method":"item/agentMessage/delta","params":{"threadId":"th-1","itemId":"m1","delta":"The preview is above."}}'
  emit '{"method":"turn/completed","params":{"threadId":"th-1","turn":{"id":"t-1","status":"completed"}}}'
  ;;

*scenario:title*)
  for want in '"sandbox":"read-only"' '"ephemeral":true' '"baseInstructions":"You generate session titles.' '"features.shell_tool":false' '"mcp_servers.test.enabled":false' '"features.multi_agent":false' '"features.multi_agent_v2":false' '"agents.enabled":false'; do
    has "$thread_line" "$want" || { fail_turn "$tid" "title restriction missing"; exit 0; }
  done
  has "$turnline" '"sandboxPolicy":{"type":"readOnly"}' || { fail_turn "$tid" "title turn not read-only"; exit 0; }
  emit "{\"id\":$tid,\"result\":{\"turn\":{\"id\":\"t-1\"}}}"
  emit '{"method":"item/agentMessage/delta","params":{"threadId":"th-1","delta":"Fix Login Flow"}}'
  emit '{"method":"turn/completed","params":{"threadId":"th-1","turn":{"id":"t-1"}}}'
  ;;


*scenario:reasoning*)
  emit "{\"id\":$tid,\"result\":{\"turn\":{\"id\":\"t-1\"}}}"
  emit '{"method":"item/started","params":{"threadId":"th-1","item":{"id":"call_alpha","type":"subAgentActivity","kind":"spawned","agentThreadId":"child-1","agentPath":"/root/alpha"}}}'
  emit '{"method":"item/reasoning/summaryPartAdded","params":{"threadId":"th-1","itemId":"r1","summaryIndex":0}}'
  emit '{"method":"item/reasoning/summaryTextDelta","params":{"threadId":"th-1","itemId":"r1","summaryIndex":0,"delta":"**Implementing file"}}'
  emit '{"method":"item/reasoning/summaryTextDelta","params":{"threadId":"child-1","itemId":"r1","summaryIndex":0,"delta":"**Checking"}}'
  emit '{"method":"item/reasoning/summaryTextDelta","params":{"threadId":"th-1","itemId":"r1","summaryIndex":0,"delta":" badges**"}}'
  emit '{"method":"item/reasoning/summaryPartAdded","params":{"threadId":"th-1","itemId":"r1","summaryIndex":1}}'
  emit '{"method":"item/reasoning/summaryPartAdded","params":{"threadId":"th-1","itemId":"r1","summaryIndex":1}}'
  emit '{"method":"item/reasoning/summaryTextDelta","params":{"threadId":"th-1","itemId":"r1","summaryIndex":1,"delta":"**Preparing fixture screenshots**"}}'
  emit '{"method":"item/reasoning/summaryTextDelta","params":{"threadId":"child-1","itemId":"r1","summaryIndex":0,"delta":" layout**"}}'
  emit '{"method":"item/reasoning/summaryPartAdded","params":{"threadId":"child-1","itemId":"r1","summaryIndex":1}}'
  emit '{"method":"item/reasoning/summaryTextDelta","params":{"threadId":"child-1","itemId":"r1","delta":"Inspecting the output panel."}}'
  emit '{"method":"item/reasoning/summaryTextDelta","params":{"threadId":"th-1","itemId":"r2","summaryIndex":0,"delta":"Checking the final result."}}'
  emit '{"method":"turn/completed","params":{"threadId":"child-1","turn":{"id":"ct-1"}}}'
  emit '{"method":"turn/completed","params":{"threadId":"th-1","turn":{"id":"t-1"}}}'
  ;;

*scenario:publication*)
  emit "{\"id\":$tid,\"result\":{\"turn\":{\"id\":\"publication-turn\"}}}"
  emit '{"method":"item/agentMessage/delta","params":{"itemId":"publication-answer","delta":"Publication turn completed"}}'
  emit '{"method":"turn/completed","params":{"turn":{"id":"publication-turn","status":"completed"}}}'
  ;;

*scenario:happy*)
  for want in '"method":"turn/start"' '"effort":"ultra"' '"model":"gpt-5.6-sol"' \
    '"sandboxPolicy":{"type":"dangerFullAccess"}' \
    '"approvalPolicy":"never"' '"summary":"auto"' \
    '"serviceTier":"fast"'; do
    has "$turnline" "$want" || { fail_turn "$tid" "turn param missing: $want"; exit 0; }
  done
  for want in '"approvalPolicy":"never"' '"sandbox":"danger-full-access"' '"cwd":"/tmp"' \
    '"serviceTier":"fast"'; do
    has "$thread_line" "$want" || { fail_turn "$tid" "thread param missing: $want"; exit 0; }
  done
  for unwanted in 'approvalsReviewer' 'collaborationMode'; do
    if has "$thread_line" "$unwanted" || has "$turnline" "$unwanted"; then
      fail_turn "$tid" "full access sent $unwanted"; exit 0
    fi
  done
  for want in '"optOutNotificationMethods":[' '"turn/diff/updated"' '"item/fileChange/outputDelta"'; do
    has "$init_line" "$want" || { fail_turn "$tid" "initialize opt-out missing: $want"; exit 0; }
  done
  if has "$init_line" '"item/commandExecution/outputDelta"'; then
    fail_turn "$tid" "initialize opted out of command output"; exit 0
  fi
  emit "{\"id\":$tid,\"result\":{\"turn\":{\"id\":\"t-1\"}}}"
  emit '{"method":"turn/started","params":{"turn":{"id":"t-1"}}}'
  emit '{"method":"item/agentMessage/delta","params":{"itemId":"m1","delta":"Hello"}}'
  emit '{"method":"item/reasoning/textDelta","params":{"itemId":"r1","textDelta":"thinking hard"}}'
  emit '{"method":"item/reasoning/summaryTextDelta","params":{"itemId":"r1","delta":"summary"}}'
  emit '{"method":"item/started","params":{"item":{"id":"c1","type":"commandExecution","command":"ls -la"}}}'
  emit '{"method":"item/completed","params":{"item":{"id":"c1","type":"commandExecution","command":"ls -la","status":"completed","exitCode":1}}}'
  emit '{"method":"item/started","params":{"item":{"id":"f1","type":"fileChange","changes":[{"path":"/tmp/new.rs","kind":"add"}]}}}'
  emit '{"method":"item/completed","params":{"item":{"id":"f1","type":"fileChange","status":"completed","changes":[{"path":"/tmp/new.rs","kind":"add"}]}}}'
  emit '{"method":"item/started","params":{"item":{"id":"mcp1","type":"mcpToolCall","server":"linear","tool":"search","arguments":{"q":"bug"}}}}'
  emit '{"method":"item/completed","params":{"item":{"id":"mcp1","type":"mcpToolCall","server":"linear","tool":"search","status":"failed"}}}'
  emit '{"method":"item/started","params":{"item":{"id":"w1","type":"webSearch","query":"rust"}}}'
  emit '{"method":"item/completed","params":{"item":{"id":"w1","type":"webSearch","query":"rust"}}}'
  emit '{"method":"item/completed","params":{"item":{"id":"td1","type":"todoList","items":[{"text":"a","completed":true},{"text":"b","completed":false}]}}}'
  emit '{"method":"item/completed","params":{"item":{"id":"m1","type":"agentMessage","text":"Hello world"}}}'
  emit '{"method":"item/completed","params":{"item":{"id":"m2","type":"agentMessage","text":"unstreamed tail"}}}'
  emit '{"method":"some/unknownNotification","params":{"x":1}}'
  emit '{"method":"thread/tokenUsage/updated","params":{"tokenUsage":{"last":{"inputTokens":42,"outputTokens":7}}}}'
  emit '{"method":"turn/completed","params":{"turn":{"id":"t-1"}}}'
  ;;

*scenario:child-identity*)
  emit "{\"id\":$tid,\"result\":{\"turn\":{\"id\":\"t-1\"}}}"
  cat "$(dirname "$0")/codex/child-identity.jsonl"
  ;;

*scenario:v1-subagents*)
  emit "{\"id\":$tid,\"result\":{\"turn\":{\"id\":\"t-1\"}}}"
  cat "$(dirname "$0")/codex/v1-subagents.jsonl"
  ;;

*scenario:v2-lifecycle*)
  emit "{\"id\":$tid,\"result\":{\"turn\":{\"id\":\"t-1\"}}}"
  cat "$(dirname "$0")/codex/v2-lifecycle.jsonl"
  ;;

*scenario:subagent*)
  emit "{\"id\":$tid,\"result\":{\"turn\":{\"id\":\"t-1\"}}}"
  emit '{"method":"turn/started","params":{"threadId":"th-1","turn":{"id":"t-1"}}}'
  emit '{"method":"item/started","params":{"threadId":"th-1","item":{"id":"call_alpha","type":"subAgentActivity","kind":"started","agentThreadId":"child-1","agentPath":"/root/alpha"}}}'
  emit '{"method":"item/completed","params":{"threadId":"th-1","item":{"id":"call_alpha","type":"subAgentActivity","kind":"started","agentThreadId":"child-1","agentPath":"/root/alpha"}}}'
  emit '{"method":"item/started","params":{"threadId":"th-1","item":{"id":"call_root","type":"subAgentActivity","kind":"interacted","agentThreadId":"th-1","agentPath":"/root"}}}'
  emit '{"method":"thread/status/changed","params":{"threadId":"child-1","status":{"type":"running"}}}'
  emit '{"method":"item/agentMessage/delta","params":{"threadId":"child-1","itemId":"cm1","delta":"child says hi"}}'
  emit '{"method":"item/started","params":{"threadId":"child-1","item":{"id":"cs1","type":"commandExecution","command":"echo hi"}}}'
  emit '{"method":"item/completed","params":{"threadId":"child-1","item":{"id":"cs1","type":"commandExecution","command":"echo hi","status":"completed","exitCode":0}}}'
  emit '{"method":"item/started","params":{"threadId":"child-1","item":{"id":"cu1","type":"userMessage","text":"also check the rebuild"}}}'
  emit '{"method":"item/completed","params":{"threadId":"child-1","item":{"id":"cu1","type":"userMessage","text":"also check the rebuild"}}}'
  emit '{"method":"turn/completed","params":{"threadId":"child-1","turn":{"id":"ct-1"}}}'
  emit '{"method":"item/agentMessage/delta","params":{"threadId":"th-1","itemId":"m1","delta":"parent still going"}}'
  emit '{"method":"thread/somethingBrandNew","params":{"threadId":"child-1"}}'
  emit '{"method":"thread/closed","params":{"threadId":"child-1"}}'
  emit '{"method":"item/completed","params":{"threadId":"th-1","item":{"id":"subagent-completed-alpha","type":"subAgentActivity","kind":"completed","agentThreadId":"child-1","agentPath":"/root/alpha"}}}'
  emit '{"method":"turn/completed","params":{"threadId":"th-1","turn":{"id":"t-1"}}}'
  ;;

*scenario:steer-item*)
  emit "{\"id\":$tid,\"result\":{\"turn\":{\"id\":\"t-1\"}}}"
  emit '{"method":"turn/started","params":{"threadId":"th-1","turn":{"id":"t-1"}}}'
  emit '{"method":"item/agentMessage/delta","params":{"threadId":"th-1","itemId":"m1","delta":"first"}}'
  read -r steerline || exit 1
  has "$steerline" '"method":"turn/steer"' || exit 8
  cid=$(printf '%s' "$steerline" | sed 's/.*"clientUserMessageId":"\([^"]*\)".*/\1/')
  [ -n "$cid" ] && [ "$cid" != "$steerline" ] || exit 8
  emit "{\"id\":$(rid "$steerline"),\"result\":{\"turnId\":\"t-1\"}}"
  emit '{"method":"item/agentMessage/delta","params":{"threadId":"th-1","itemId":"m1","delta":"-still-first"}}'
  emit '{"method":"item/completed","params":{"threadId":"th-1","item":{"type":"agentMessage","id":"m1","text":"first-still-first"}}}'
  emit "{\"method\":\"item/started\",\"params\":{\"threadId\":\"th-1\",\"item\":{\"type\":\"userMessage\",\"id\":\"u2\",\"clientId\":\"$cid\",\"content\":[{\"type\":\"text\",\"text\":\"redirect please\"}]}}}"
  emit '{"method":"item/agentMessage/delta","params":{"threadId":"th-1","itemId":"m2","delta":"steered"}}'
  emit '{"method":"turn/completed","params":{"threadId":"th-1","turn":{"id":"t-1","status":"completed"}}}'
  ;;

*scenario:stale-completion*)
  emit "{\"id\":$tid,\"result\":{\"turn\":{\"id\":\"t-1\"}}}"
  emit '{"method":"turn/started","params":{"threadId":"th-1","turn":{"id":"t-1"}}}'
  emit '{"method":"item/agentMessage/delta","params":{"threadId":"th-1","itemId":"m1","delta":"before"}}'
  emit '{"method":"turn/completed","params":{"threadId":"th-1","turn":{"id":"t-zombie","status":"completed"}}}'
  emit '{"method":"item/agentMessage/delta","params":{"threadId":"th-1","itemId":"m1","delta":"after"}}'
  emit '{"method":"turn/completed","params":{"threadId":"th-1","turn":{"id":"t-1","status":"completed"}}}'
  emit '{"method":"turn/completed","params":{"threadId":"th-1","turn":{"id":"t-1","status":"completed"}}}'
  ;;

*scenario:stop-before-announce*)
  emit "{\"id\":$tid,\"result\":{\"turn\":{\"id\":\"t-1\"}}}"
  emit '{"method":"item/agentMessage/delta","params":{"threadId":"th-1","itemId":"m1","delta":"working"}}'
  if read -t 1 early; then
    has "$early" '"method":"turn/interrupt"' &&
      emit "{\"id\":$(rid "$early"),\"error\":{\"code\":-32600,\"message\":\"no active turn to interrupt\"}}"
    exec sleep 30
  fi
  emit '{"method":"turn/started","params":{"threadId":"th-1","turn":{"id":"t-1"}}}'
  read -r intline || exit 1
  has "$intline" '"method":"turn/interrupt"' && has "$intline" '"turnId":"t-1"' || exit 9
  emit "{\"id\":$(rid "$intline"),\"result\":{}}"
  emit '{"method":"turn/completed","params":{"threadId":"th-1","turn":{"id":"t-1","status":"interrupted"}}}'
  cat >/dev/null
  ;;

*scenario:background-commands*)
  emit "{\"id\":$tid,\"result\":{\"turn\":{\"id\":\"t-1\"}}}"
  emit '{"method":"turn/started","params":{"threadId":"th-1","turn":{"id":"t-1"}}}'
  emit '{"method":"item/started","params":{"threadId":"th-1","item":{"type":"commandExecution","id":"bg","command":"npm run dev","processId":"codex-pty-7","status":"inProgress"}}}'
  emit '{"method":"turn/completed","params":{"threadId":"th-1","turn":{"id":"t-1","status":"completed"}}}'
  read -r next || exit 1
  emit "{\"id\":$(rid "$next"),\"result\":{\"turn\":{\"id\":\"t-2\"}}}"
  emit '{"method":"turn/started","params":{"threadId":"th-1","turn":{"id":"t-2"}}}'
  emit '{"method":"item/started","params":{"threadId":"th-1","item":{"type":"commandExecution","id":"fg","command":"sleep 60","processId":"999999","status":"inProgress"}}}'
  emit '{"method":"item/agentMessage/delta","params":{"threadId":"th-1","itemId":"m2","delta":"running"}}'
  read -r intline || exit 1
  has "$intline" '"method":"turn/interrupt"' || exit 9
  emit "{\"id\":$(rid "$intline"),\"result\":{}}"
  emit '{"method":"turn/completed","params":{"threadId":"th-1","turn":{"id":"t-2","status":"interrupted"}}}'
  while read -r last; do
    has "$last" '"method":"thread/backgroundTerminals/list"' || break
    has "$last" '"threadId":"th-1"' || exit 9
    emit "{\"id\":$(rid "$last"),\"result\":{\"data\":[{\"processId\":\"codex-pty-7\",\"itemId\":\"bg\",\"command\":\"npm run dev\",\"cwd\":\"/tmp\",\"osPid\":null}],\"nextCursor\":null}}"
  done
  has "$last" '"method":"turn/start"' || exit 9
  emit "{\"id\":$(rid "$last"),\"result\":{\"turn\":{\"id\":\"t-3\"}}}"
  emit '{"method":"turn/started","params":{"threadId":"th-1","turn":{"id":"t-3"}}}'
  emit '{"method":"item/completed","params":{"threadId":"th-1","item":{"type":"commandExecution","id":"bg","status":"completed"}}}'
  emit '{"method":"turn/completed","params":{"threadId":"th-1","turn":{"id":"t-3","status":"completed"}}}'
  cat >/dev/null
  ;;

*scenario:background-terminate*)
  emit "{\"id\":$tid,\"result\":{\"turn\":{\"id\":\"t-1\"}}}"
  emit '{"method":"turn/started","params":{"threadId":"th-1","turn":{"id":"t-1"}}}'
  emit '{"method":"item/started","params":{"threadId":"th-1","item":{"type":"commandExecution","id":"bg","command":"/usr/bin/zsh -lc '"'"'npm run dev'"'"'","processId":"codex-pty-7","status":"inProgress"}}}'
  emit '{"method":"item/commandExecution/outputDelta","params":{"threadId":"th-1","turnId":"t-1","itemId":"bg","delta":"\u001b[32mready\u001b[0m on :3000\r\n"}}'
  emit '{"method":"turn/completed","params":{"threadId":"th-1","turn":{"id":"t-1","status":"completed"}}}'
  read -r stop || exit 1
  has "$stop" '"method":"thread/backgroundTerminals/terminate"' || exit 9
  has "$stop" '"processId":"codex-pty-7"' || exit 9
  emit "{\"id\":$(rid "$stop"),\"result\":{\"terminated\":true}}"
  emit '{"method":"item/completed","params":{"threadId":"th-1","item":{"type":"commandExecution","id":"bg","status":"failed","exitCode":143}}}'
  cat >/dev/null
  ;;

*scenario:wake-fallback*)
  emit "{\"id\":$tid,\"result\":{\"turn\":{\"id\":\"t-1\"}}}"
  emit '{"method":"turn/started","params":{"threadId":"th-1","turn":{"id":"t-1"}}}'
  emit '{"method":"item/agentMessage/delta","params":{"itemId":"m1","delta":"working"}}'
  while [ ! -f "$FAKE_WAKE" ]; do sleep 0.01; done
  retry='{"method":"error","params":{"threadId":"th-1","turnId":"t-1","willRetry":true,"error":{"message":"Connection reset by peer"}}}'
  emit "$retry"
  read -r steerline || exit 1
  echo "$steerline" >> "$FAKE_WAKE"
  emit "{\"id\":$(rid "$steerline"),\"result\":{\"turnId\":\"t-1\"}}"
  emit "$retry"
  read -r stop || exit 1
  echo "$stop" >> "$FAKE_WAKE"
  while [ ! -f "$FAKE_WAKE.ack" ]; do sleep 0.01; done
  if has "$turnline" 'reject'; then
    emit "{\"id\":$(rid "$stop"),\"error\":{\"code\":-32602,\"message\":\"already stopped\"}}"
  else
    emit "{\"id\":$(rid "$stop"),\"result\":{}}"
  fi
  if has "$turnline" 'finished'; then
    emit '{"method":"turn/completed","params":{"threadId":"th-1","turn":{"id":"t-1","status":"completed"}}}'
  else
    emit '{"method":"turn/completed","params":{"threadId":"th-1","turn":{"id":"t-1","status":"interrupted"}}}'
  fi
  while read -r next; do
    if has "$next" '"method":"turn/interrupt"'; then
      emit "{\"id\":$(rid "$next"),\"result\":{}}"
      continue
    fi
    echo "$next" >> "$FAKE_WAKE"
    emit "{\"id\":$(rid "$next"),\"result\":{\"turn\":{\"id\":\"t-2\"}}}"
    emit '{"method":"turn/started","params":{"threadId":"th-1","turn":{"id":"t-2"}}}'
    emit '{"method":"item/agentMessage/delta","params":{"itemId":"m2","delta":"continued"}}'
    emit '{"method":"turn/completed","params":{"threadId":"th-1","turn":{"id":"t-2","status":"completed"}}}'
  done
  ;;

*scenario:wake-race*)
  emit "{\"id\":$tid,\"result\":{\"turn\":{\"id\":\"t-1\"}}}"
  emit '{"method":"turn/started","params":{"threadId":"th-1","turn":{"id":"t-1"}}}'
  emit '{"method":"item/agentMessage/delta","params":{"itemId":"m1","delta":"working"}}'
  while [ ! -f "$FAKE_WAKE" ]; do sleep 0.01; done
  if ! has "$turnline" 'silent'; then
    emit '{"method":"error","params":{"threadId":"th-1","turnId":"t-1","willRetry":true,"error":{"message":"Connection reset by peer"}}}'
  fi
  if has "$turnline" 'reject'; then
    read -r steerline || exit 1
    echo "$steerline" >> "$FAKE_WAKE"
    emit "{\"id\":$(rid "$steerline"),\"error\":{\"code\":-32602,\"message\":\"turn already completed\"}}"
  fi
  emit '{"method":"turn/completed","params":{"threadId":"th-1","turn":{"id":"t-1","status":"completed"}}}'
  while read -r extra; do
    echo "$extra" >> "$FAKE_WAKE"
    emit "{\"id\":$(rid "$extra"),\"error\":{\"code\":-32602,\"message\":\"unexpected request\"}}"
  done
  ;;

*scenario:steer-race*)
  emit "{\"id\":$tid,\"result\":{\"turn\":{\"id\":\"t-1\"}}}"
  emit '{"method":"turn/started","params":{"turn":{"id":"t-1"}}}'
  read -r steerline || exit 1
  sid=$(rid "$steerline")
  has "$steerline" '"method":"turn/steer"' ||
    { emit "{\"id\":$sid,\"result\":{}}"; emit '{"method":"turn/failed","params":{"turn":{"id":"t-1","error":{"message":"expected turn/steer"}}}}'; exit 0; }
  emit "{\"id\":$sid,\"error\":{\"code\":-32602,\"message\":\"turn already completed\"}}"
  emit '{"method":"turn/completed","params":{"turn":{"id":"t-1"}}}'
  read -r followline || exit 1
  fid=$(rid "$followline")
  if has "$steerline" '"type":"skill"'; then
    has "$followline" '"type":"skill"' && has "$followline" '"path":"/repo/followup/SKILL.md"' ||
      { fail_turn "$fid" "native skill lost on steer fallback"; exit 0; }
  fi
  if has "$followline" '"method":"turn/start"' && has "$followline" 'redirect please'; then
    emit "{\"id\":$fid,\"result\":{\"turn\":{\"id\":\"t-2\"}}}"
    emit '{"method":"turn/started","params":{"turn":{"id":"t-2"}}}'
    emit '{"method":"item/agentMessage/delta","params":{"itemId":"m2","delta":"fallback"}}'
    emit '{"method":"turn/completed","params":{"turn":{"id":"t-2"}}}'
  else
    fail_turn "$fid" "expected fallback turn/start with steer text"
  fi
  ;;

*scenario:steer*)
  emit "{\"id\":$tid,\"result\":{\"turn\":{\"id\":\"t-1\"}}}"
  emit '{"method":"turn/started","params":{"turn":{"id":"t-1"}}}'
  emit '{"method":"item/agentMessage/delta","params":{"itemId":"m1","delta":"first"}}'
  read -r steerline || exit 1
  sid=$(rid "$steerline")
  if has "$steerline" '"method":"turn/steer"' &&
    has "$steerline" '"expectedTurnId":"t-1"' &&
    has "$steerline" 'redirect please'; then
    emit "{\"id\":$sid,\"result\":{}}"
    emit '{"method":"item/agentMessage/delta","params":{"itemId":"m1","delta":"steered"}}'
    emit '{"method":"turn/completed","params":{"turn":{"id":"t-1"}}}'
  else
    emit "{\"id\":$sid,\"error\":{\"code\":-32600,\"message\":\"bad steer\"}}"
    emit '{"method":"turn/failed","params":{"turn":{"id":"t-1","error":{"message":"steer verification failed"}}}}'
  fi
  ;;

*scenario:approve*)
  for want in '"approvalPolicy":"untrusted"' '"sandbox":"read-only"' '"approvalsReviewer":"user"'; do
    has "$thread_line" "$want" || { fail_turn "$tid" "supervised thread param missing: $want"; exit 0; }
  done
  for want in '"approvalPolicy":"untrusted"' '"sandboxPolicy":{"type":"readOnly"}' '"approvalsReviewer":"user"'; do
    has "$turnline" "$want" || { fail_turn "$tid" "supervised turn param missing: $want"; exit 0; }
  done
  emit "{\"id\":$tid,\"result\":{\"turn\":{\"id\":\"t-1\"}}}"
  emit '{"method":"turn/started","params":{"turn":{"id":"t-1"}}}'
  emit '{"id":101,"method":"item/commandExecution/requestApproval","params":{"itemId":"c1","command":"rm -rf /tmp/x"}}'
  read -r a1 || exit 1
  { has "$a1" '"id":101' && has "$a1" '"decision":"accept"'; } ||
    { emit '{"method":"turn/failed","params":{"turn":{"id":"t-1","error":{"message":"command approval not accepted"}}}}'; exit 0; }
  emit '{"id":102,"method":"item/fileChange/requestApproval","params":{"itemId":"f1","changes":[{"path":"/tmp/a.rs","kind":"update"}]}}'
  read -r a2 || exit 1
  { has "$a2" '"id":102' && has "$a2" '"decision":"accept"'; } ||
    { emit '{"method":"turn/failed","params":{"turn":{"id":"t-1","error":{"message":"file approval not accepted"}}}}'; exit 0; }
  emit '{"method":"turn/completed","params":{"turn":{"id":"t-1"}}}'
  ;;

*scenario:auto-edits*)
  for want in '"approvalPolicy":"untrusted"' '"sandbox":"workspace-write"' '"approvalsReviewer":"user"'; do
    has "$thread_line" "$want" || { fail_turn "$tid" "auto-edits thread param missing: $want"; exit 0; }
  done
  for want in '"approvalPolicy":"untrusted"' '"type":"workspaceWrite"' '"networkAccess":true' '"approvalsReviewer":"user"'; do
    has "$turnline" "$want" || { fail_turn "$tid" "auto-edits turn param missing: $want"; exit 0; }
  done
  has "$turnline" 'collaborationMode' && { fail_turn "$tid" "collaborationMode without plan"; exit 0; }
  emit "{\"id\":$tid,\"result\":{\"turn\":{\"id\":\"t-1\"}}}"
  emit '{"method":"turn/started","params":{"turn":{"id":"t-1"}}}'
  emit '{"id":401,"method":"item/fileChange/requestApproval","params":{"itemId":"f1","changes":[{"path":"/outside/a.rs","kind":"update"}]}}'
  read -r a1 || exit 1
  { has "$a1" '"id":401' && has "$a1" '"decision":"accept"'; } ||
    { emit '{"method":"turn/failed","params":{"turn":{"id":"t-1","error":{"message":"file change not accepted"}}}}'; exit 0; }
  emit '{"id":402,"method":"item/commandExecution/requestApproval","params":{"itemId":"c1","command":"git push"}}'
  read -r a2 || exit 1
  { has "$a2" '"id":402' && has "$a2" '"decision":"decline"'; } ||
    { emit '{"method":"turn/failed","params":{"turn":{"id":"t-1","error":{"message":"command not declined"}}}}'; exit 0; }
  emit '{"id":403,"method":"item/permissions/requestApproval","params":{"itemId":"p1","reason":"fetch","permissions":{"network":{"enabled":true}}}}'
  read -r a3 || exit 1
  { has "$a3" '"id":403' && has "$a3" '"permissions":{}'; } ||
    { emit '{"method":"turn/failed","params":{"turn":{"id":"t-1","error":{"message":"permissions not refused"}}}}'; exit 0; }
  emit '{"method":"turn/completed","params":{"turn":{"id":"t-1"}}}'
  ;;

*scenario:plan*)
  for want in '"collaborationMode":{' '"mode":"plan"' '"model":"gpt-5.6-sol"' '"reasoning_effort":"ultra"' \
    '"developer_instructions":null' '"approvalPolicy":"never"'; do
    has "$turnline" "$want" || { fail_turn "$tid" "plan turn param missing: $want"; exit 0; }
  done
  emit "{\"id\":$tid,\"result\":{\"turn\":{\"id\":\"t-1\"}}}"
  emit '{"method":"turn/started","params":{"turn":{"id":"t-1"}}}'
  emit '{"method":"item/agentMessage/delta","params":{"itemId":"m1","delta":"Here is the plan."}}'
  emit '{"method":"item/completed","params":{"item":{"id":"m1","type":"agentMessage","text":"Here is the plan."}}}'
  emit '{"method":"item/plan/delta","params":{"itemId":"p1","delta":"# Plan"}}'
  emit '{"method":"item/completed","params":{"item":{"id":"p1","type":"plan","text":"# Plan\n\n1. Read\n2. Change\n"}}}'
  emit '{"method":"turn/completed","params":{"turn":{"id":"t-1","status":"completed"}}}'
  n=2
  for want in 'build it|"mode":"default"|"approvalPolicy":"untrusted"' \
    'plain|"mode":"default"|"approvalPolicy":"untrusted"'; do
    read -r next || exit 1
    text=${want%%|*}; rest=${want#*|}; mode=${rest%%|*}; policy=${rest#*|}
    { has "$next" '"method":"turn/start"' && has "$next" "\"text\":\"$text\"" \
      && has "$next" '"collaborationMode":{' && has "$next" "$mode" && has "$next" "$policy" \
      && has "$next" '"sandboxPolicy":{"type":"readOnly"}' && ! has "$next" '"mode":"plan"'; } \
      || { fail_turn "$(rid "$next")" "turn $n: wanted $text with $mode $policy"; exit 0; }
    emit "{\"id\":$(rid "$next"),\"result\":{\"turn\":{\"id\":\"t-$n\"}}}"
    emit "{\"method\":\"turn/started\",\"params\":{\"turn\":{\"id\":\"t-$n\"}}}"
    emit "{\"method\":\"item/agentMessage/delta\",\"params\":{\"itemId\":\"m$n\",\"delta\":\"$text\"}}"
    emit "{\"method\":\"turn/completed\",\"params\":{\"turn\":{\"id\":\"t-$n\",\"status\":\"completed\"}}}"
    n=$((n + 1))
  done
  cat >/dev/null
  ;;

*scenario:leave-plan*)
  for want in '"collaborationMode":{' '"mode":"default"' '"model":"gpt-resumed"' '"reasoning_effort":"medium"'; do
    has "$turnline" "$want" || { fail_turn "$tid" "leave-plan turn param missing: $want"; exit 0; }
  done
  emit "{\"id\":$tid,\"result\":{\"turn\":{\"id\":\"t-1\"}}}"
  emit '{"method":"turn/started","params":{"turn":{"id":"t-1"}}}'
  emit '{"method":"turn/completed","params":{"turn":{"id":"t-1","status":"completed"}}}'
  ;;

*scenario:decline*)
  emit "{\"id\":$tid,\"result\":{\"turn\":{\"id\":\"t-1\"}}}"
  emit '{"method":"turn/started","params":{"turn":{"id":"t-1"}}}'
  emit '{"id":201,"method":"item/commandExecution/requestApproval","params":{"itemId":"c1","command":"rm -rf /"}}'
  read -r a1 || exit 1
  { has "$a1" '"id":201' && has "$a1" '"decision":"decline"'; } ||
    { emit '{"method":"turn/failed","params":{"turn":{"id":"t-1","error":{"message":"expected decline"}}}}'; exit 0; }
  emit '{"method":"turn/completed","params":{"turn":{"id":"t-1"}}}'
  ;;

*scenario:interrupt*)
  emit "{\"id\":$tid,\"result\":{\"turn\":{\"id\":\"t-1\"}}}"
  emit '{"method":"turn/started","params":{"turn":{"id":"t-1"}}}'
  emit '{"method":"item/agentMessage/delta","params":{"itemId":"m1","delta":"working"}}'
  read -r intline || exit 1
  iid=$(rid "$intline")
  if has "$intline" '"method":"turn/interrupt"' && has "$intline" '"turnId":"t-1"'; then
    emit "{\"id\":$iid,\"result\":{}}"
    emit '{"method":"turn/aborted","params":{"turn":{"id":"t-1"}}}'
  else
    emit "{\"id\":$iid,\"result\":{}}"
    emit '{"method":"turn/failed","params":{"turn":{"id":"t-1","error":{"message":"expected turn/interrupt"}}}}'
  fi
  ;;

*scenario:stop-in-place*)
  emit "{\"id\":$tid,\"result\":{\"turn\":{\"id\":\"t-1\"}}}"
  emit '{"method":"turn/started","params":{"turn":{"id":"t-1"}}}'
  emit '{"method":"item/agentMessage/delta","params":{"itemId":"m1","delta":"working"}}'
  read -r intline || exit 1
  iid=$(rid "$intline")
  has "$intline" '"method":"turn/interrupt"' && has "$intline" '"turnId":"t-1"' || exit 8
  emit "{\"id\":$iid,\"result\":{}}"
  emit '{"method":"turn/completed","params":{"turn":{"id":"t-1","status":"interrupted"}}}'
  read -r nextline || exit 1
  has "$nextline" '"method":"turn/start"' && has "$nextline" '"threadId":"th-1"' || exit 9
  emit "{\"id\":$(rid "$nextline"),\"result\":{\"turn\":{\"id\":\"t-2\"}}}"
  emit '{"method":"turn/started","params":{"turn":{"id":"t-2"}}}'
  emit '{"method":"item/agentMessage/delta","params":{"itemId":"m2","delta":"resumed"}}'
  emit '{"method":"turn/completed","params":{"turn":{"id":"t-2","status":"completed"}}}'
  cat >/dev/null
  ;;

*scenario:reconfigure*)
  emit "{\"id\":$tid,\"result\":{\"turn\":{\"id\":\"t-1\"}}}"
  emit '{"method":"turn/started","params":{"turn":{"id":"t-1"}}}'
  emit '{"method":"item/agentMessage/delta","params":{"itemId":"m1","delta":"working"}}'
  sleep 0.5
  emit '{"method":"turn/completed","params":{"turn":{"id":"t-1","status":"completed"}}}'
  n=2
  for want in 'to-b|"model":"model-b"|"effort":"low"' \
    'back-to-a|"model":"gpt-5.6-sol"|"effort":"ultra"' \
    'plain|"model":"gpt-5.6-sol"|"effort":"ultra"'; do
    read -r next || exit 1
    text=${want%%|*}; rest=${want#*|}; model=${rest%%|*}; effort=${rest#*|}
    { has "$next" '"method":"turn/start"' && has "$next" "\"text\":\"$text\"" \
      && has "$next" "$model" && has "$next" "$effort"; } \
      || { fail_turn "$(rid "$next")" "turn $n: wanted $text with $model $effort"; exit 0; }
    emit "{\"id\":$(rid "$next"),\"result\":{\"turn\":{\"id\":\"t-$n\"}}}"
    emit "{\"method\":\"turn/started\",\"params\":{\"turn\":{\"id\":\"t-$n\"}}}"
    emit "{\"method\":\"item/agentMessage/delta\",\"params\":{\"itemId\":\"m$n\",\"delta\":\"$text\"}}"
    emit "{\"method\":\"turn/completed\",\"params\":{\"turn\":{\"id\":\"t-$n\",\"status\":\"completed\"}}}"
    n=$((n + 1))
  done
  cat >/dev/null
  ;;

*scenario:wedge*)
  emit "{\"id\":$tid,\"result\":{\"turn\":{\"id\":\"t-1\"}}}"
  emit '{"method":"turn/started","params":{"turn":{"id":"t-1"}}}'
  emit '{"method":"item/agentMessage/delta","params":{"itemId":"m1","delta":"working"}}'
  exec sleep 30
  ;;

*scenario:retry-errors*)
  resets=$(( $(date +%s) + 2 * 3600 + 600 ))
  emit "{\"id\":$tid,\"result\":{\"turn\":{\"id\":\"t-1\"}}}"
  emit '{"method":"turn/started","params":{"threadId":"th-1","turn":{"id":"t-1"}}}'
  emit "{\"method\":\"account/rateLimits/updated\",\"params\":{\"rateLimits\":{\"primary\":{\"usedPercent\":100,\"windowDurationMins\":300,\"resetsAt\":$resets},\"secondary\":null}}}"
  emit '{"method":"error","params":{"threadId":"th-1","turnId":"t-1","willRetry":true,"error":{"message":"Reconnecting... 1/5 (rate limit)","codexErrorInfo":{"responseStreamDisconnected":{"httpStatusCode":429}}}}}'
  emit '{"method":"error","params":{"threadId":"th-1","turnId":"t-1","willRetry":true,"error":{"message":"Reconnecting... 2/5 (rate limit)","codexErrorInfo":{"responseStreamDisconnected":{"httpStatusCode":429}}}}}'
  emit '{"method":"error","params":{"threadId":"th-1","turnId":"t-1","willRetry":false,"error":{"message":"You have hit your usage limit.","codexErrorInfo":"usageLimitExceeded"}}}'
  emit '{"method":"turn/completed","params":{"threadId":"th-1","turn":{"id":"t-1","status":"failed","error":{"message":"You have hit your usage limit.","codexErrorInfo":"usageLimitExceeded"}}}}'
  ;;

*scenario:crash-after-error*)
  emit "{\"id\":$tid,\"result\":{\"turn\":{\"id\":\"t-1\"}}}"
  emit '{"method":"turn/started","params":{"threadId":"th-1","turn":{"id":"t-1"}}}'
  emit '{"method":"error","params":{"threadId":"th-1","turnId":"t-1","willRetry":false,"error":{"message":"unexpected status 401 Unauthorized: Incorrect API key provided","codexErrorInfo":{"httpConnectionFailed":{"httpStatusCode":401}}}}}'
  echo 'thread main panicked at session.rs: lost the model client' >&2
  exit 3
  ;;

*scenario:foreign-interrupt*)
  emit "{\"id\":$tid,\"result\":{\"turn\":{\"id\":\"t-1\"}}}"
  emit '{"method":"turn/started","params":{"threadId":"th-1","turn":{"id":"t-1"}}}'
  emit '{"method":"item/agentMessage/delta","params":{"threadId":"th-1","itemId":"m1","delta":"half an ans"}}'
  emit '{"method":"turn/completed","params":{"threadId":"th-1","turn":{"id":"t-1","status":"interrupted"}}}'
  ;;

*scenario:server-requests*)
  emit "{\"id\":$tid,\"result\":{\"turn\":{\"id\":\"t-1\"}}}"
  emit '{"method":"turn/started","params":{"threadId":"th-1","turn":{"id":"t-1"}}}'
  emit '{"id":301,"method":"item/permissions/requestApproval","params":{"threadId":"th-1","turnId":"t-1","itemId":"p1","cwd":"/tmp","startedAtMs":1,"reason":"fetch deps","permissions":{"network":{"enabled":true}}}}'
  read -r r1 || exit 1
  { has "$r1" '"id":301' && has "$r1" '"permissions":{"network":{"enabled":true}}' && has "$r1" '"scope":"turn"'; } ||
    { emit '{"method":"turn/completed","params":{"turn":{"id":"t-1","status":"failed","error":{"message":"permissions not granted"}}}}'; exit 0; }
  emit '{"id":302,"method":"mcpServer/elicitation/request","params":{"threadId":"th-1","serverName":"auth","mode":"url","message":"Sign in","url":"https://example.invalid","elicitationId":"e1"}}'
  read -r r2 || exit 1
  { has "$r2" '"id":302' && has "$r2" '"action":"decline"' && ! has "$r2" '"error"'; } ||
    { emit '{"method":"turn/completed","params":{"turn":{"id":"t-1","status":"failed","error":{"message":"url elicitation not declined"}}}}'; exit 0; }
  emit '{"id":303,"method":"mcpServer/elicitation/request","params":{"threadId":"th-1","serverName":"deploy","mode":"form","message":"Ship it?","requestedSchema":{"type":"object","required":["confirm"],"properties":{"confirm":{"type":"boolean","title":"Confirm"}}}}}'
  read -r r3 || exit 1
  { has "$r3" '"id":303' && has "$r3" '"action":"accept"' && has "$r3" '"confirm":true'; } ||
    { emit '{"method":"turn/completed","params":{"turn":{"id":"t-1","status":"failed","error":{"message":"form elicitation not answered"}}}}'; exit 0; }
  emit '{"id":304,"method":"brand/newRequest","params":{}}'
  read -r r4 || exit 1
  { has "$r4" '"id":304' && has "$r4" '"code":-32601'; } ||
    { emit '{"method":"turn/completed","params":{"turn":{"id":"t-1","status":"failed","error":{"message":"unknown request not refused"}}}}'; exit 0; }
  emit '{"method":"turn/completed","params":{"threadId":"th-1","turn":{"id":"t-1","status":"completed"}}}'
  ;;

*scenario:fail*)
  emit "{\"id\":$tid,\"result\":{\"turn\":{\"id\":\"t-1\"}}}"
  emit '{"method":"turn/started","params":{"turn":{"id":"t-1"}}}'
  emit '{"method":"turn/failed","params":{"turn":{"id":"t-1","error":{"message":"boom"}}}}'
  ;;

*scenario:resumed-child*)
  emit "{\"id\":$tid,\"result\":{\"turn\":{\"id\":\"t-2\"}}}"
  emit '{"method":"turn/started","params":{"threadId":"child-alpha","turn":{"id":"alpha-resumed"}}}'
  emit '{"method":"item/completed","params":{"threadId":"th-resumed","item":{"type":"subAgentActivity","id":"resumed-interaction","kind":"interacted","agentThreadId":"child-alpha","agentPath":"/root/alpha"}}}'
  emit '{"method":"item/completed","params":{"threadId":"child-alpha","item":{"type":"agentMessage","id":"resumed-answer","text":"resumed alpha"}}}'
  emit '{"method":"turn/completed","params":{"threadId":"child-alpha","turn":{"id":"alpha-resumed","status":"completed"}}}'
  emit '{"method":"turn/completed","params":{"threadId":"th-resumed","turn":{"id":"t-2","status":"completed"}}}'
  ;;

*scenario:resumed*)
  emit "{\"id\":$tid,\"result\":{\"turn\":{\"id\":\"t-1\"}}}"
  emit '{"method":"turn/started","params":{"turn":{"id":"t-1"}}}'
  emit '{"method":"turn/completed","params":{"turn":{"id":"t-1"}}}'
  ;;

*)
  fail_turn "$tid" "unknown scenario"
  ;;
esac
