#!/bin/sh

[ -n "$FAKE_CLAUDE_LOG" ] && echo launch >> "$FAKE_CLAUDE_LOG" && echo $$ >> "$FAKE_CLAUDE_LOG.pids"
read -r first || exit 1
initialized=false
while :; do
  case "$first" in
    *'"request_id":"zeron_initialize"'*)
      case "$first" in *'"perTaskStopAffordance":true'*) initialized=true ;; esac
      printf '%s\n' '{"type":"control_response","response":{"subtype":"success","request_id":"zeron_initialize","response":{}}}'
      read -r first || exit 1
      ;;
    *) break ;;
  esac
done

[ -n "$FAKE_CLAUDE_LOG" ] && echo prompt >> "$FAKE_CLAUDE_LOG" && printf '%s\n' "$first" >> "$FAKE_CLAUDE_LOG.first"

emit() { printf '%s\n' "$1"; }
uuid_of() { printf '%s\n' "$1" | sed 's/.*"uuid":"\([^"]*\)".*/\1/'; }

case "$first" in

*scenario:command-echo*)
  content=$(printf '%s\n' "$first" | sed 's/.*"content":"\([^"]*\)".*/\1/')
  emit "{\"type\":\"stream_event\",\"event\":{\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"$content\"}}}"
  emit '{"type":"result","subtype":"success","result":"echoed","usage":{"input_tokens":1,"output_tokens":1},"session_id":"sess-command-echo"}'
  ;;

*scenario:clear*)
  fid=$(uuid_of "$first")
  emit "{\"type\":\"command_lifecycle\",\"command_uuid\":\"$fid\",\"state\":\"queued\"}"
  emit "{\"type\":\"command_lifecycle\",\"command_uuid\":\"$fid\",\"state\":\"started\"}"
  emit '{"type":"conversation_reset","new_conversation_id":"sess-cleared","trigger":"clear","session_id":"sess-old"}'
  emit '{"type":"system","subtype":"background_tasks_changed","tasks":[],"session_id":"sess-old"}'
  emit '{"type":"system","subtype":"init","model":"claude-test","cwd":"/tmp","tools":[],"session_id":"sess-cleared"}'
  emit "{\"type\":\"user\",\"uuid\":\"$fid\",\"isReplay\":true,\"session_id\":\"sess-cleared\",\"message\":{\"role\":\"user\",\"content\":\"<command-name>/clear</command-name>\"}}"
  emit '{"type":"result","subtype":"success","is_error":false,"result":"","local_command":"clear","usage":{"input_tokens":0,"output_tokens":0},"modelUsage":{},"session_id":"sess-cleared"}'
  emit "{\"type\":\"command_lifecycle\",\"command_uuid\":\"$fid\",\"state\":\"completed\"}"
  ;;

*scenario:title*)
  tools_off=false
  system_set=false
  mcp_off=false
  while [ "$#" -gt 0 ]; do
    case "$1" in
      --tools) shift; [ "$1" = "" ] && tools_off=true ;;
      --system-prompt) shift; case "$1" in "You generate session titles."*) system_set=true ;; esac ;;
      --strict-mcp-config) mcp_off=true ;;
      --dangerously-skip-permissions) exit 1 ;;
    esac
    shift
  done
  [ "$tools_off" = true ] && [ "$system_set" = true ] && [ "$mcp_off" = true ] || exit 1
  emit '{"type":"control_request","request_id":"title-tool","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"touch should-not-exist"}}}'
  read -r response || exit 1
  case "$response" in *'"behavior":"deny"'*) ;; *) exit 1 ;; esac
  emit '{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"Fix Login Flow"}}}'
  emit '{"type":"result","subtype":"success","result":"Fix Login Flow","usage":{"input_tokens":1,"output_tokens":1},"session_id":"sess-title"}'
  ;;

*scenario:native-subagents*)
  tools='"Bash","Task","Workflow"'
  server='native subagents'
  for arg in "$@"; do
    [ "$arg" = "--disallowedTools=Agent,Task,Workflow" ] && tools='"Bash"'
    case "$arg" in *'"ZERON_SIDE_CHATS_ONLY":"1"'*) server='side chats only' ;; esac
  done
  emit "{\"type\":\"system\",\"subtype\":\"init\",\"model\":\"claude-fable-5\",\"tools\":[$tools],\"cwd\":\"/tmp\",\"session_id\":\"sess-native\"}"
  emit "{\"type\":\"stream_event\",\"event\":{\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"$server\"}}}"
  emit '{"type":"result","subtype":"success","result":"ok","usage":{"input_tokens":1,"output_tokens":1},"session_id":"sess-native"}'
  ;;


*scenario:happy*)
  emit '{"type":"system","subtype":"init","model":"claude-fable-5","tools":["Bash","Read"],"cwd":"/tmp","session_id":"sess-1"}'
  emit '{"type":"system","subtype":"init","model":"claude-fable-5","tools":["Bash","Read"],"cwd":"/tmp","session_id":"sess-1"}'
  emit '{"type":"system","subtype":"thinking_tokens","tokens":12}'
  emit '{"type":"system","subtype":"session_state_changed","state":"running"}'
  emit '{"type":"stream_event","parent_tool_use_id":null,"event":{"type":"content_block_delta","delta":{"type":"thinking_delta","thinking":"pondering"}}}'
  emit '{"type":"stream_event","parent_tool_use_id":null,"event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"Hello"}}}'
  emit '{"type":"stream_event","parent_tool_use_id":"sub-1","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"SUBAGENT"}}}'
  emit '{"type":"assistant","parent_tool_use_id":"sub-1","message":{"content":[{"type":"tool_use","id":"sub-tool","name":"Bash","input":{"command":"echo sub"}}]}}'
  emit '{"type":"user","parent_tool_use_id":"sub-1","message":{"content":[{"type":"tool_result","tool_use_id":"sub-tool","is_error":false}]}}'
  emit '{"type":"assistant","parent_tool_use_id":null,"message":{"content":[{"type":"text","text":"Hello"},{"type":"tool_use","id":"tool-1","name":"Bash","input":{"command":"ls -la"}},{"type":"tool_use","id":"tool-2","name":"mcp__linear__search","input":{"q":"bug"}}]}}'
  emit '{"type":"user","parent_tool_use_id":null,"message":{"content":[{"type":"tool_result","tool_use_id":"tool-1","is_error":false},{"type":"tool_result","tool_use_id":"tool-2","is_error":true}]}}'
  emit '{"type":"rate_limit_event","rate_limit_info":{"status":"allowed"}}'
  emit '{"type":"result","subtype":"success","result":"done!","errors":[],"usage":{"input_tokens":10,"output_tokens":20},"session_id":"sess-1","total_cost_usd":0.01}'
  ;;

*scenario:wake*)
  emit '{"type":"system","subtype":"init","model":"claude-fable-5","tools":["Bash"],"cwd":"/tmp","session_id":"sess-wake"}'
  emit '{"type":"assistant","parent_tool_use_id":null,"message":{"content":[{"type":"tool_use","id":"toolu_agent","name":"Agent","input":{"description":"background task","run_in_background":true}}]}}'
  emit '{"type":"stream_event","parent_tool_use_id":null,"event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"LAUNCHED"}}}'
  emit '{"type":"result","subtype":"success","result":"LAUNCHED","errors":[],"usage":{"input_tokens":5,"output_tokens":5},"session_id":"sess-wake"}'
  emit '{"type":"stream_event","parent_tool_use_id":"toolu_agent","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"sub working"}}}'
  emit '{"type":"assistant","parent_tool_use_id":"toolu_agent","message":{"content":[{"type":"tool_use","id":"sub-t1","name":"Bash","input":{"command":"sleep 1"}}]}}'
  emit '{"type":"user","parent_tool_use_id":"toolu_agent","message":{"content":[{"type":"tool_result","tool_use_id":"sub-t1","is_error":false}]}}'
  emit '{"type":"system","subtype":"init","model":"claude-fable-5","tools":["Bash"],"cwd":"/tmp","session_id":"sess-wake"}'
  emit '{"type":"stream_event","parent_tool_use_id":null,"event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"subagent finished"}}}'
  emit '{"type":"result","subtype":"success","result":"wrapped up","errors":[],"usage":{"input_tokens":3,"output_tokens":3},"session_id":"sess-wake"}'
  ;;

*scenario:shellwake*)
  emit '{"type":"system","subtype":"init","model":"claude-fable-5","tools":["Bash"],"cwd":"/tmp","session_id":"sess-shellwake"}'
  emit '{"type":"assistant","parent_tool_use_id":null,"message":{"content":[{"type":"tool_use","id":"toolu_bg","name":"Bash","input":{"command":"cargo test","run_in_background":true}}]}}'
  emit '{"type":"system","subtype":"background_tasks_changed","tasks":[{"task_id":"bn1","task_type":"local_bash","description":"Run the tests"},{"task_id":"ag1","task_type":"local_agent","description":"Review the diff"}]}'
  emit '{"type":"system","subtype":"task_started","task_id":"bn1","tool_use_id":"toolu_bg"}'
  emit '{"type":"user","parent_tool_use_id":null,"message":{"content":[{"type":"tool_result","tool_use_id":"toolu_bg","is_error":false,"content":"Command running in background with ID: bn1."}]}}'
  emit '{"type":"stream_event","parent_tool_use_id":null,"event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"waiting on the tests"}}}'
  emit '{"type":"result","subtype":"success","result":"waiting on the tests","errors":[],"usage":{"input_tokens":5,"output_tokens":5},"session_id":"sess-shellwake"}'
  sleep 0.3
  emit '{"type":"system","subtype":"task_notification","task_id":"bn1","status":"completed"}'
  emit '{"type":"system","subtype":"background_tasks_changed","tasks":[]}'
  emit '{"type":"system","subtype":"init","model":"claude-fable-5","tools":["Bash"],"cwd":"/tmp","session_id":"sess-shellwake"}'
  emit '{"type":"stream_event","parent_tool_use_id":null,"event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"tests passed"}}}'
  emit '{"type":"result","subtype":"success","result":"tests passed","errors":[],"usage":{"input_tokens":3,"output_tokens":3},"session_id":"sess-shellwake"}'
  ;;

*scenario:askuser*)
  emit '{"type":"system","subtype":"init","model":"claude-fable-5","tools":["Bash"],"cwd":"/tmp","session_id":"sess-ask"}'
  emit '{"type":"control_request","request_id":"cr-0","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"ls"}}}'
  read -r resp0 || exit 1
  case "$resp0" in
  *'"request_id":"cr-0"'*'"behavior":"allow"'*) ;;
  *)
    emit '{"type":"result","subtype":"error_during_execution","errors":["bash tool was not allowed"],"usage":{"input_tokens":1,"output_tokens":1},"session_id":"sess-ask"}'
    exit 0
    ;;
  esac
  emit '{"type":"control_request","request_id":"cr-1","request":{"subtype":"can_use_tool","tool_name":"AskUserQuestion","input":{"questions":[{"header":"Choice","question":"Pick one","options":["A","B"],"multiSelect":false}]}}}'
  read -r resp1 || exit 1
  case "$resp1" in
  *'"behavior":"allow"'*)
    case "$resp1" in
    *'"Pick one":"B"'*)
      emit '{"type":"result","subtype":"success","result":"answered","errors":[],"usage":{"input_tokens":1,"output_tokens":1},"session_id":"sess-ask"}'
      ;;
    *)
      emit '{"type":"result","subtype":"error_during_execution","errors":["answers missing from updatedInput"],"usage":{"input_tokens":1,"output_tokens":1},"session_id":"sess-ask"}'
      ;;
    esac
    ;;
  *)
    emit '{"type":"result","subtype":"error_during_execution","errors":["AskUserQuestion was denied"],"usage":{"input_tokens":1,"output_tokens":1},"session_id":"sess-ask"}'
    ;;
  esac
  ;;

*scenario:closed-question*)
  emit '{"type":"system","subtype":"init","model":"claude-fable-5","tools":[],"cwd":"/tmp","session_id":"sess-ask"}'
  emit '{"type":"control_request","request_id":"cr-1","request":{"subtype":"can_use_tool","tool_name":"AskUserQuestion","input":{"questions":[{"header":"Choice","question":"Pick one","options":["A","B"],"multiSelect":false}]}}}'
  read -r resp1 || exit 1
  case "$resp1" in
  *'"request_id":"cr-1"'*'"behavior":"deny"'*'dismissed'*)
    emit '{"type":"result","subtype":"success","result":"declined","errors":[],"usage":{"input_tokens":1,"output_tokens":1},"session_id":"sess-ask"}'
    ;;
  *)
    emit '{"type":"result","subtype":"error_during_execution","errors":["closed questions were not denied"],"usage":{"input_tokens":1,"output_tokens":1},"session_id":"sess-ask"}'
    ;;
  esac
  ;;

*scenario:steer*)
  emit '{"type":"system","subtype":"init","model":"claude-fable-5","tools":[],"cwd":"/tmp","session_id":"sess-steer"}'
  emit '{"type":"stream_event","parent_tool_use_id":null,"event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"first"}}}'
  read -r steer || exit 1
  case "$steer" in *'"priority":"now"'*) ;; *) exit 9 ;; esac
  emit '{"type":"stream_event","parent_tool_use_id":null,"event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"-still-first"}}}'
  emit "$steer"
  content=$(printf '%s\n' "$steer" | sed 's/.*"content":"\([^"]*\)".*/\1/')
  emit "{\"type\":\"stream_event\",\"parent_tool_use_id\":null,\"event\":{\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"steered:$content\"}}}"
  emit '{"type":"result","subtype":"success","result":"steered","errors":[],"usage":{"input_tokens":1,"output_tokens":1},"session_id":"sess-steer"}'
  ;;

*scenario:lifecycle-now-steer*)
  fid=$(uuid_of "$first")
  emit "{\"type\":\"command_lifecycle\",\"command_uuid\":\"$fid\",\"state\":\"queued\"}"
  emit "{\"type\":\"command_lifecycle\",\"command_uuid\":\"$fid\",\"state\":\"started\"}"
  emit '{"type":"system","subtype":"init","model":"claude-sonnet-5-5","tools":["Bash"],"cwd":"/tmp","session_id":"sess-lc"}'
  emit "$first"
  emit '{"type":"stream_event","parent_tool_use_id":null,"event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"essay"}}}'
  read -r steer || exit 1
  case "$steer" in *'"priority":"now"'*) ;; *) exit 9 ;; esac
  sid=$(uuid_of "$steer")
  emit "{\"type\":\"command_lifecycle\",\"command_uuid\":\"$sid\",\"state\":\"queued\"}"
  emit '{"type":"result","subtype":"success","is_error":false,"terminal_reason":"aborted_streaming","result":"essay","errors":[],"usage":{"input_tokens":1,"output_tokens":1},"session_id":"sess-lc"}'
  emit "{\"type\":\"command_lifecycle\",\"command_uuid\":\"$fid\",\"state\":\"cancelled\"}"
  emit "{\"type\":\"command_lifecycle\",\"command_uuid\":\"$sid\",\"state\":\"started\"}"
  emit '{"type":"system","subtype":"init","model":"claude-sonnet-5-5","tools":["Bash"],"cwd":"/tmp","session_id":"sess-lc"}'
  emit "$steer"
  emit '{"type":"assistant","parent_tool_use_id":null,"message":{"content":[{"type":"tool_use","id":"tool-sleep","name":"Bash","input":{"command":"sleep 8"}}]}}'
  sleep "${FAKE_CLAUDE_TOOL_SECS:-6}"
  emit '{"type":"user","parent_tool_use_id":null,"message":{"content":[{"type":"tool_result","tool_use_id":"tool-sleep","is_error":false}]}}'
  emit '{"type":"stream_event","parent_tool_use_id":null,"event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"DONE"}}}'
  emit '{"type":"result","subtype":"success","is_error":false,"terminal_reason":"completed","result":"DONE","errors":[],"usage":{"input_tokens":1,"output_tokens":1},"session_id":"sess-lc"}'
  emit "{\"type\":\"command_lifecycle\",\"command_uuid\":\"$sid\",\"state\":\"completed\"}"
  ;;

*scenario:lifecycle-queued-behind-end*)
  fid=$(uuid_of "$first")
  emit "{\"type\":\"command_lifecycle\",\"command_uuid\":\"$fid\",\"state\":\"started\"}"
  emit '{"type":"system","subtype":"init","model":"claude-sonnet-5-5","tools":[],"cwd":"/tmp","session_id":"sess-q"}'
  emit '{"type":"stream_event","parent_tool_use_id":null,"event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"first answer"}}}'
  read -r steer || exit 1
  sid=$(uuid_of "$steer")
  emit "{\"type\":\"command_lifecycle\",\"command_uuid\":\"$sid\",\"state\":\"queued\"}"
  emit '{"type":"result","subtype":"success","is_error":false,"terminal_reason":"completed","result":"first answer","errors":[],"usage":{"input_tokens":1,"output_tokens":1},"session_id":"sess-q"}'
  emit "{\"type\":\"command_lifecycle\",\"command_uuid\":\"$fid\",\"state\":\"completed\"}"
  sleep 1
  emit "{\"type\":\"command_lifecycle\",\"command_uuid\":\"$sid\",\"state\":\"started\"}"
  emit "$steer"
  emit '{"type":"stream_event","parent_tool_use_id":null,"event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"second answer"}}}'
  emit '{"type":"result","subtype":"success","is_error":false,"terminal_reason":"completed","result":"second answer","errors":[],"usage":{"input_tokens":1,"output_tokens":1},"session_id":"sess-q"}'
  emit "{\"type\":\"command_lifecycle\",\"command_uuid\":\"$sid\",\"state\":\"completed\"}"
  ;;

*scenario:typed-fork-steer-boundary*)
  fid=$(uuid_of "$first")
  emit "{\"type\":\"command_lifecycle\",\"command_uuid\":\"$fid\",\"state\":\"queued\"}"
  emit "{\"type\":\"command_lifecycle\",\"command_uuid\":\"$fid\",\"state\":\"started\"}"
  emit '{"type":"system","subtype":"task_started","task_id":"t1","description":"/probe","subagent_type":"general-purpose","task_type":"local_agent","skip_transcript":true,"ambient":true,"prompt":"Probe.","is_backgrounded":false,"spawn_depth":1}'
  read -r steer || exit 1
  case "$steer" in *'"priority":"next"'*) ;; *) exit 9 ;; esac
  sid=$(uuid_of "$steer")
  emit "{\"type\":\"command_lifecycle\",\"command_uuid\":\"$sid\",\"state\":\"queued\"}"
  emit '{"type":"system","subtype":"task_notification","task_id":"t1","status":"completed","summary":"/probe","skip_transcript":true,"ambient":true}'
  emit '{"type":"system","subtype":"init","model":"claude-sonnet-5-5","tools":[],"cwd":"/tmp","session_id":"sess-tfb"}'
  emit '{"type":"user","parent_tool_use_id":"forked-command-probe","message":{"role":"user","content":[{"type":"text","text":"Probe."}]}}'
  emit '{"type":"assistant","parent_tool_use_id":"forked-command-probe","message":{"content":[{"type":"text","text":"probed"}]}}'
  emit '{"type":"assistant","parent_tool_use_id":null,"local_command_source":"<local-command-stdout>probed</local-command-stdout>","message":{"model":"<synthetic>","role":"assistant","content":[{"type":"text","text":"probed"}]}}'
  emit "{\"type\":\"user\",\"parent_tool_use_id\":null,\"uuid\":\"$fid\",\"isReplay\":true,\"message\":{\"role\":\"user\",\"content\":\"/probe\"}}"
  emit '{"type":"result","subtype":"success","is_error":false,"num_turns":0,"result":"probed","errors":[],"usage":{"input_tokens":0,"output_tokens":0},"session_id":"sess-tfb"}'
  emit "{\"type\":\"command_lifecycle\",\"command_uuid\":\"$fid\",\"state\":\"completed\"}"
  emit "{\"type\":\"command_lifecycle\",\"command_uuid\":\"$sid\",\"state\":\"started\"}"
  emit '{"type":"system","subtype":"init","model":"claude-sonnet-5-5","tools":[],"cwd":"/tmp","session_id":"sess-tfb"}'
  emit "$steer"
  emit '{"type":"stream_event","parent_tool_use_id":null,"event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"second answer"}}}'
  emit '{"type":"result","subtype":"success","is_error":false,"num_turns":1,"result":"second answer","errors":[],"usage":{"input_tokens":1,"output_tokens":1},"session_id":"sess-tfb"}'
  emit "{\"type\":\"command_lifecycle\",\"command_uuid\":\"$sid\",\"state\":\"completed\"}"
  cat >/dev/null
  ;;

*scenario:stop-held*)
  fid=$(uuid_of "$first")
  emit "{\"type\":\"command_lifecycle\",\"command_uuid\":\"$fid\",\"state\":\"started\"}"
  emit '{"type":"system","subtype":"init","model":"claude-sonnet-5-5","tools":[],"cwd":"/tmp","session_id":"sess-sh"}'
  emit '{"type":"stream_event","parent_tool_use_id":null,"event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"first answer"}}}'
  read -r steer || exit 1
  sid=$(uuid_of "$steer")
  emit "{\"type\":\"command_lifecycle\",\"command_uuid\":\"$sid\",\"state\":\"queued\"}"
  emit '{"type":"result","subtype":"success","is_error":false,"result":"first answer","errors":[],"usage":{"input_tokens":1,"output_tokens":1},"session_id":"sess-sh"}'
  emit "{\"type\":\"command_lifecycle\",\"command_uuid\":\"$fid\",\"state\":\"completed\"}"
  read -r stop || exit 1
  case "$stop" in *'"subtype":"interrupt"'*) ;; *) exit 8 ;; esac
  rid=$(printf '%s\n' "$stop" | sed 's/.*"request_id":"\([^"]*\)".*/\1/')
  sleep 0.5
  emit "{\"type\":\"command_lifecycle\",\"command_uuid\":\"$sid\",\"state\":\"started\"}"
  emit "{\"type\":\"control_response\",\"response\":{\"subtype\":\"success\",\"request_id\":\"$rid\",\"response\":{\"still_queued\":[]}}}"
  emit '{"type":"result","subtype":"error_during_execution","errors":["[ede_diagnostic] result_type=user last_content_type=n/a stop_reason=tool_use"],"usage":{"input_tokens":1,"output_tokens":1},"session_id":"sess-sh"}'
  emit "{\"type\":\"command_lifecycle\",\"command_uuid\":\"$sid\",\"state\":\"cancelled\"}"
  read -r next || exit 1
  nid=$(uuid_of "$next")
  emit "{\"type\":\"command_lifecycle\",\"command_uuid\":\"$nid\",\"state\":\"started\"}"
  emit "$next"
  emit '{"type":"stream_event","parent_tool_use_id":null,"event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"replacement"}}}'
  sleep 0.3
  emit '{"type":"result","subtype":"success","is_error":false,"result":"replacement","errors":[],"usage":{"input_tokens":1,"output_tokens":1},"session_id":"sess-sh"}'
  emit "{\"type\":\"command_lifecycle\",\"command_uuid\":\"$nid\",\"state\":\"completed\"}"
  cat >/dev/null
  ;;

*scenario:stop-unconfirmed-replacement*)
  emit '{"type":"system","subtype":"init","model":"claude-sonnet-5-5","tools":[],"cwd":"/tmp","session_id":"sess-su"}'
  emit '{"type":"stream_event","parent_tool_use_id":null,"event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"working"}}}'
  read -r stop || exit 1
  case "$stop" in *'"subtype":"interrupt"'*) ;; *) exit 8 ;; esac
  rid=$(printf '%s\n' "$stop" | sed 's/.*"request_id":"\([^"]*\)".*/\1/')
  emit "{\"type\":\"control_response\",\"response\":{\"subtype\":\"success\",\"request_id\":\"$rid\",\"response\":{\"still_queued\":[]}}}"
  emit '{"type":"result","subtype":"error_during_execution","errors":["[ede_diagnostic] result_type=user last_content_type=n/a stop_reason=tool_use"],"usage":{"input_tokens":1,"output_tokens":1},"session_id":"sess-su"}'
  read -r next || exit 1
  emit '{"type":"stream_event","parent_tool_use_id":null,"event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"new reply"}}}'
  emit '{"type":"result","subtype":"success","is_error":false,"result":"new reply","errors":[],"usage":{"input_tokens":1,"output_tokens":1},"session_id":"sess-su"}'
  cat >/dev/null
  ;;

*scenario:stop-late-duplicate*)
  emit '{"type":"system","subtype":"init","model":"claude-sonnet-5-5","tools":[],"cwd":"/tmp","session_id":"sess-ld"}'
  emit '{"type":"stream_event","parent_tool_use_id":null,"event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"working"}}}'
  read -r stop || exit 1
  case "$stop" in *'"subtype":"interrupt"'*) ;; *) exit 8 ;; esac
  rid=$(printf '%s\n' "$stop" | sed 's/.*"request_id":"\([^"]*\)".*/\1/')
  emit "{\"type\":\"control_response\",\"response\":{\"subtype\":\"success\",\"request_id\":\"$rid\",\"response\":{\"still_queued\":[]}}}"
  emit '{"type":"result","subtype":"error_during_execution","errors":["[ede_diagnostic] result_type=user last_content_type=n/a stop_reason=tool_use"],"usage":{"input_tokens":1,"output_tokens":1},"session_id":"sess-ld"}'
  sleep 0.5
  emit '{"type":"result","subtype":"error_during_execution","errors":["late duplicate"],"usage":{"input_tokens":7,"output_tokens":7},"session_id":"sess-ld"}'
  cat >/dev/null
  ;;

*scenario:stop-typed-fork*)
  emit '{"type":"system","subtype":"task_started","task_id":"t1","description":"/probe","subagent_type":"general-purpose","task_type":"local_agent","skip_transcript":true,"ambient":true,"prompt":"Probe.","is_backgrounded":false,"spawn_depth":1}'
  read -r stop || exit 1
  case "$stop" in *'"subtype":"interrupt"'*) ;; *) exit 8 ;; esac
  rid=$(printf '%s\n' "$stop" | sed 's/.*"request_id":"\([^"]*\)".*/\1/')
  emit "{\"type\":\"control_response\",\"response\":{\"subtype\":\"success\",\"request_id\":\"$rid\",\"response\":{\"still_queued\":[]}}}"
  while read -r next; do
    case "$next" in *'"type":"user"'*) break ;; esac
  done
  case "$next" in
    *'"priority":"now"'*) priority=now ;;
    *'"priority":"next"'*) priority=next ;;
    *) priority=none ;;
  esac
  emit "{\"type\":\"stream_event\",\"parent_tool_use_id\":null,\"event\":{\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"priority:$priority\"}}}"
  cat >/dev/null
  ;;

*scenario:typed-fork-replay*)
  frames="$(dirname "$0")/claude/live-2.1.310-typed-forked-command.jsonl"
  head -n 3 "$frames"
  i=0
  while [ ! -e release ] && [ "$i" -lt 400 ]; do
    sleep 0.05
    i=$((i + 1))
  done
  tail -n +4 "$frames"
  cat >/dev/null
  ;;

*scenario:typed-fork-parked-steer*)
  fid=$(uuid_of "$first")
  emit "{\"type\":\"command_lifecycle\",\"command_uuid\":\"$fid\",\"state\":\"started\"}"
  emit '{"type":"system","subtype":"init","model":"claude-sonnet-5-5","tools":[],"cwd":"/tmp","session_id":"sess-tps"}'
  emit '{"type":"stream_event","parent_tool_use_id":null,"event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"first answer"}}}'
  emit '{"type":"result","subtype":"success","is_error":false,"result":"first answer","errors":[],"usage":{"input_tokens":1,"output_tokens":1},"session_id":"sess-tps"}'
  emit "{\"type\":\"command_lifecycle\",\"command_uuid\":\"$fid\",\"state\":\"completed\"}"
  read -r steer || exit 1
  sid=$(uuid_of "$steer")
  emit "{\"type\":\"command_lifecycle\",\"command_uuid\":\"$sid\",\"state\":\"queued\"}"
  emit "{\"type\":\"command_lifecycle\",\"command_uuid\":\"$sid\",\"state\":\"started\"}"
  emit '{"type":"system","subtype":"task_started","task_id":"t2","description":"/probe","subagent_type":"general-purpose","task_type":"local_agent","skip_transcript":true,"ambient":true,"prompt":"Probe.","is_backgrounded":false,"spawn_depth":1}'
  i=0
  while [ ! -e release ] && [ "$i" -lt 400 ]; do
    sleep 0.05
    i=$((i + 1))
  done
  emit '{"type":"system","subtype":"task_notification","task_id":"t2","status":"completed","summary":"/probe","skip_transcript":true,"ambient":true}'
  emit '{"type":"system","subtype":"init","model":"claude-sonnet-5-5","tools":[],"cwd":"/tmp","session_id":"sess-tps"}'
  emit '{"type":"user","parent_tool_use_id":"forked-command-probe","message":{"role":"user","content":[{"type":"text","text":"Probe."}]}}'
  emit '{"type":"assistant","parent_tool_use_id":"forked-command-probe","message":{"content":[{"type":"text","text":"probed"}]}}'
  emit '{"type":"assistant","parent_tool_use_id":null,"local_command_source":"<local-command-stdout>probed</local-command-stdout>","message":{"model":"<synthetic>","role":"assistant","content":[{"type":"text","text":"probed"}]}}'
  emit "{\"type\":\"user\",\"parent_tool_use_id\":null,\"uuid\":\"$sid\",\"isReplay\":true,\"message\":{\"role\":\"user\",\"content\":\"/probe\"}}"
  emit '{"type":"result","subtype":"success","is_error":false,"num_turns":0,"result":"probed","errors":[],"usage":{"input_tokens":0,"output_tokens":0},"session_id":"sess-tps"}'
  emit "{\"type\":\"command_lifecycle\",\"command_uuid\":\"$sid\",\"state\":\"completed\"}"
  cat >/dev/null
  ;;

*scenario:typed-fork-on-disk*)
  frames="$(dirname "$0")/claude/live-2.1.310-typed-fork-slow-steps.jsonl"
  session="$CLAUDE_CONFIG_DIR/projects/-p/133a2e35-c338-4601-8108-99dcb7d09af2"
  mkdir -p "$session/subagents"
  head -n 1 "$frames"
  cp "$(dirname "$0")/claude/live-2.1.310-typed-fork-slow-steps-transcript.jsonl" \
    "$session/subagents/agent-ae74593bb0c051579.jsonl"
  i=0
  while [ ! -e release ] && [ "$i" -lt 400 ]; do
    sleep 0.05
    i=$((i + 1))
  done
  tail -n +2 "$frames"
  cat >/dev/null
  ;;

*scenario:lifecycle-queued-cancelled*)
  fid=$(uuid_of "$first")
  emit "{\"type\":\"command_lifecycle\",\"command_uuid\":\"$fid\",\"state\":\"started\"}"
  emit '{"type":"system","subtype":"init","model":"claude-sonnet-5-5","tools":[],"cwd":"/tmp","session_id":"sess-qc"}'
  read -r steer || exit 1
  sid=$(uuid_of "$steer")
  emit "{\"type\":\"command_lifecycle\",\"command_uuid\":\"$sid\",\"state\":\"queued\"}"
  emit '{"type":"result","subtype":"success","is_error":false,"result":"only","errors":[],"usage":{"input_tokens":1,"output_tokens":1},"session_id":"sess-qc"}'
  emit "{\"type\":\"command_lifecycle\",\"command_uuid\":\"$fid\",\"state\":\"completed\"}"
  emit "{\"type\":\"command_lifecycle\",\"command_uuid\":\"$sid\",\"state\":\"cancelled\"}"
  exec sleep 30
  ;;

*scenario:reconfigure*)
  emit '{"type":"system","subtype":"init","model":"claude-sonnet-5-5","tools":[],"cwd":"/tmp","session_id":"sess-rc"}'
  emit '{"type":"result","subtype":"success","result":"first","errors":[],"usage":{"input_tokens":1,"output_tokens":1},"session_id":"sess-rc"}'
  read -r model || exit 1
  case "$model" in *'"subtype":"set_model"'*) ;; *) exit 11 ;; esac
  case "$model" in *'"model":"claude-haiku-4-5"'*) ;; *) exit 11 ;; esac
  read -r flags || exit 1
  case "$flags" in *'"subtype":"apply_flag_settings"'*) ;; *) exit 12 ;; esac
  case "$flags" in *'"effortLevel":"high"'*) ;; *) exit 13 ;; esac
  case "$flags" in *'"fastMode":null'*) ;; *) exit 14 ;; esac
  read -r prompt || exit 1
  case "$prompt" in *'"type":"user"'*) ;; *) exit 15 ;; esac
  case "$prompt" in *'switched'*) ;; *) exit 15 ;; esac
  emit '{"type":"system","subtype":"init","model":"claude-haiku-4-5","tools":[],"cwd":"/tmp","session_id":"sess-rc"}'
  emit "$prompt"
  emit '{"type":"stream_event","parent_tool_use_id":null,"event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"on haiku"}}}'
  emit '{"type":"result","subtype":"success","result":"on haiku","errors":[],"usage":{"input_tokens":1,"output_tokens":1},"session_id":"sess-rc"}'
  read -r again || exit 1
  case "$again" in *'"type":"user"'*) ;; *) exit 16 ;; esac
  case "$again" in *'same again'*) ;; *) exit 16 ;; esac
  emit "$again"
  emit '{"type":"result","subtype":"success","result":"same","errors":[],"usage":{"input_tokens":1,"output_tokens":1},"session_id":"sess-rc"}'
  ;;

*scenario:approvals*)
  mode=none
  skip=none
  prev=
  for arg in "$@"; do
    [ "$prev" = "--permission-mode" ] && mode=$arg
    case "$arg" in *skip-permissions) skip=$arg ;; esac
    prev=$arg
  done
  emit "{\"type\":\"system\",\"subtype\":\"init\",\"model\":\"claude-fable-5\",\"tools\":[],\"cwd\":\"/tmp\",\"session_id\":\"sess-ap\",\"permissionMode\":\"$mode\"}"
  answer() {
    read -r resp || exit 1
    case "$resp" in
    *"\"request_id\":\"$1\""*'"behavior":"allow"'*'"mode":"'*)
      printf 'allow:%s' "$(printf '%s\n' "$resp" | sed 's/.*"mode":"\([^"]*\)".*/\1/')"
      ;;
    *"\"request_id\":\"$1\""*'"behavior":"allow"'*) printf allow ;;
    *"\"request_id\":\"$1\""*'"behavior":"deny"'*) printf deny ;;
    *) exit 1 ;;
    esac
  }
  emit '{"type":"control_request","request_id":"cr-bash","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"rm -rf build"}}}'
  bash=$(answer cr-bash) || exit 1
  emit '{"type":"control_request","request_id":"cr-edit","request":{"subtype":"can_use_tool","tool_name":"Edit","input":{"file_path":"/tmp/a.rs","old_string":"a","new_string":"b"}}}'
  edit=$(answer cr-edit) || exit 1
  emit '{"type":"control_request","request_id":"cr-plan","request":{"subtype":"can_use_tool","tool_name":"ExitPlanMode","input":{"plan":"Do it."}}}'
  plan=$(answer cr-plan) || exit 1
  emit "{\"type\":\"result\",\"subtype\":\"success\",\"result\":\"$mode $skip bash=$bash edit=$edit plan=$plan\",\"errors\":[],\"usage\":{\"input_tokens\":1,\"output_tokens\":1},\"session_id\":\"sess-ap\"}"
  ;;

*scenario:mode-switch*)
  emit '{"type":"system","subtype":"init","model":"claude-fable-5","tools":[],"cwd":"/tmp","session_id":"sess-ms","permissionMode":"plan"}'
  emit '{"type":"control_request","request_id":"cr-plan","request":{"subtype":"can_use_tool","tool_name":"ExitPlanMode","input":{"plan":"Do it."}}}'
  read -r resp || exit 1
  case "$resp" in *'"behavior":"allow"'*'"mode":"default"'*) ;; *) exit 21 ;; esac
  emit '{"type":"system","subtype":"status","status":null,"permissionMode":"default","session_id":"sess-ms"}'
  emit '{"type":"result","subtype":"success","result":"implemented","errors":[],"usage":{"input_tokens":1,"output_tokens":1},"session_id":"sess-ms"}'
  read -r switch || exit 1
  case "$switch" in *'"subtype":"set_permission_mode"'*) ;; *) exit 22 ;; esac
  case "$switch" in *'"mode":"plan"'*) ;; *) exit 22 ;; esac
  id=$(printf '%s\n' "$switch" | sed 's/.*"request_id":"\([^"]*\)".*/\1/')
  emit "{\"type\":\"control_response\",\"response\":{\"subtype\":\"success\",\"request_id\":\"$id\",\"response\":{\"mode\":\"plan\"}}}"
  emit '{"type":"system","subtype":"status","status":null,"permissionMode":"plan","session_id":"sess-ms"}'
  read -r prompt || exit 1
  case "$prompt" in *'plan again'*) ;; *) exit 23 ;; esac
  emit "$prompt"
  emit '{"type":"result","subtype":"success","result":"planned again","errors":[],"usage":{"input_tokens":1,"output_tokens":1},"session_id":"sess-ms"}'
  read -r switch || exit 1
  case "$switch" in *'"subtype":"set_permission_mode"'*) ;; *) exit 24 ;; esac
  case "$switch" in *'"mode":"acceptEdits"'*) ;; *) exit 24 ;; esac
  id=$(printf '%s\n' "$switch" | sed 's/.*"request_id":"\([^"]*\)".*/\1/')
  emit "{\"type\":\"control_response\",\"response\":{\"subtype\":\"success\",\"request_id\":\"$id\",\"response\":{\"mode\":\"acceptEdits\"}}}"
  emit '{"type":"system","subtype":"status","status":null,"permissionMode":"acceptEdits","session_id":"sess-ms"}'
  read -r prompt || exit 1
  case "$prompt" in *'accept edits'*) ;; *) exit 25 ;; esac
  emit "$prompt"
  emit '{"type":"control_request","request_id":"cr-bash","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"ls"}}}'
  read -r resp || exit 1
  case "$resp" in *'"request_id":"cr-bash"'*'"behavior":"deny"'*) ;; *) exit 26 ;; esac
  emit '{"type":"result","subtype":"success","result":"accepting","errors":[],"usage":{"input_tokens":1,"output_tokens":1},"session_id":"sess-ms"}'
  read -r _ || exit 0
  ;;

*scenario:resume-killed-tasks*)
  fid=$(uuid_of "$first")
  emit '{"type":"system","subtype":"task_notification","task_id":"a-1","status":"stopped"}'
  emit '{"type":"system","subtype":"task_notification","task_id":"b-1","status":"stopped"}'
  emit "{\"type\":\"command_lifecycle\",\"command_uuid\":\"$fid\",\"state\":\"queued\"}"
  emit '{"type":"system","subtype":"init","model":"claude-sonnet-5-5","tools":[],"cwd":"/tmp","session_id":"sess-rk"}'
  emit '{"type":"result","subtype":"success","is_error":false,"num_turns":0,"result":"","errors":[],"usage":{"input_tokens":0,"output_tokens":0},"session_id":"sess-rk"}'
  emit '{"type":"system","subtype":"init","model":"claude-sonnet-5-5","tools":[],"cwd":"/tmp","session_id":"sess-rk"}'
  emit '{"type":"result","subtype":"success","is_error":false,"num_turns":0,"result":"","errors":[],"usage":{"input_tokens":0,"output_tokens":0},"session_id":"sess-rk"}'
  emit "{\"type\":\"command_lifecycle\",\"command_uuid\":\"$fid\",\"state\":\"started\"}"
  emit "$first"
  emit '{"type":"stream_event","parent_tool_use_id":null,"event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"PONG"}}}'
  emit '{"type":"result","subtype":"success","is_error":false,"num_turns":1,"terminal_reason":"completed","result":"PONG","errors":[],"usage":{"input_tokens":1,"output_tokens":1},"session_id":"sess-rk"}'
  emit "{\"type\":\"command_lifecycle\",\"command_uuid\":\"$fid\",\"state\":\"completed\"}"
  ;;

*scenario:superseded-steers*)
  emit '{"type":"system","subtype":"init","model":"claude-fable-5","tools":[],"cwd":"/tmp","session_id":"sess-sup"}'
  emit '{"type":"stream_event","parent_tool_use_id":null,"event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"story"}}}'
  read -r steer1 || exit 1
  read -r steer2 || exit 1
  emit '{"type":"result","subtype":"success","result":"story","errors":[],"usage":{"input_tokens":1,"output_tokens":1},"session_id":"sess-sup"}'
  emit '{"type":"system","subtype":"init","model":"claude-fable-5","tools":[],"cwd":"/tmp","session_id":"sess-sup"}'
  emit '{"type":"result","subtype":"error_during_execution","errors":[],"usage":{"input_tokens":1,"output_tokens":1},"session_id":"sess-sup"}'
  emit '{"type":"system","subtype":"init","model":"claude-fable-5","tools":[],"cwd":"/tmp","session_id":"sess-sup"}'
  emit "$steer2"
  emit '{"type":"stream_event","parent_tool_use_id":null,"event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"answered-both"}}}'
  emit '{"type":"result","subtype":"success","result":"answered-both","errors":[],"usage":{"input_tokens":1,"output_tokens":1},"session_id":"sess-sup"}'
  ;;

*scenario:absorbed-steer*)
  emit '{"type":"system","subtype":"init","model":"claude-fable-5","tools":[],"cwd":"/tmp","session_id":"sess-abs"}'
  read -r steer || exit 1
  emit '{"type":"stream_event","parent_tool_use_id":null,"event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"absorbed"}}}'
  emit '{"type":"result","subtype":"success","result":"absorbed","errors":[],"usage":{"input_tokens":1,"output_tokens":1},"session_id":"sess-abs"}'
  exec sleep 30
  ;;

*scenario:stop-in-place*)
  [ "$initialized" = true ] || exit 7
  emit '{"type":"system","subtype":"init","model":"claude-fable-5","tools":["Bash"],"cwd":"/tmp","session_id":"sess-stop"}'
  emit '{"type":"system","subtype":"background_tasks_changed","tasks":[{"task_id":"bg-1","task_type":"local_agent","description":"scout"}]}'
  emit '{"type":"stream_event","parent_tool_use_id":null,"event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"working"}}}'
  read -r stop || exit 1
  case "$stop" in *'"subtype":"interrupt"'*) ;; *) exit 8 ;; esac
  case "$stop" in *'"cancel_queued":true'*) ;; *) exit 8 ;; esac
  rid=$(printf '%s\n' "$stop" | sed 's/.*"request_id":"\([^"]*\)".*/\1/')
  emit "{\"type\":\"control_response\",\"response\":{\"subtype\":\"success\",\"request_id\":\"$rid\",\"response\":{\"still_queued\":[]}}}"
  emit '{"type":"user","message":{"role":"user","content":[{"type":"text","text":"[Request interrupted by user]"}]},"parent_tool_use_id":null}'
  emit '{"type":"result","subtype":"error_during_execution","errors":["[ede_diagnostic] result_type=user last_content_type=n/a stop_reason=tool_use"],"usage":{"input_tokens":1,"output_tokens":1},"session_id":"sess-stop"}'
  read -r next || exit 1
  case "$next" in *'"type":"image"'*) img=yes ;; *) img=no ;; esac
  emit "$next"
  emit "{\"type\":\"stream_event\",\"parent_tool_use_id\":null,\"event\":{\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"resumed:image=$img\"}}}"
  emit '{"type":"system","subtype":"background_tasks_changed","tasks":[]}'
  emit '{"type":"result","subtype":"success","result":"resumed","errors":[],"usage":{"input_tokens":1,"output_tokens":1},"session_id":"sess-stop"}'
  read -r idle_stop || exit 1
  case "$idle_stop" in *'"subtype":"interrupt"'*) ;; *) exit 9 ;; esac
  rid=$(printf '%s\n' "$idle_stop" | sed 's/.*"request_id":"\([^"]*\)".*/\1/')
  emit "{\"type\":\"control_response\",\"response\":{\"subtype\":\"success\",\"request_id\":\"$rid\",\"response\":{\"still_queued\":[]}}}"
  cat >/dev/null
  ;;

*scenario:background-shell*)
  out="${TMPDIR:-/tmp}/fake-claude-bgsh-$$.output"
  printf 'listening on :5173\nready in 412 ms\n' >"$out"
  emit '{"type":"system","subtype":"init","model":"claude-fable-5","tools":["Bash"],"cwd":"/tmp","session_id":"sess-bgsh"}'
  emit '{"type":"assistant","message":{"content":[{"type":"tool_use","id":"toolu_dev","name":"Bash","input":{"command":"npm run dev","description":"Start the dev server","run_in_background":true}}]},"parent_tool_use_id":null}'
  emit '{"type":"system","subtype":"background_tasks_changed","tasks":[{"task_id":"bgsh","task_type":"local_bash","description":"Start the dev server"}]}'
  emit '{"type":"system","subtype":"task_started","task_id":"bgsh","tool_use_id":"toolu_dev","description":"Start the dev server","is_backgrounded":true,"task_type":"local_bash"}'
  emit "{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":[{\"tool_use_id\":\"toolu_dev\",\"type\":\"tool_result\",\"content\":\"Command running in background with ID: bgsh. Output is being written to: $out. You will be notified when it completes.\",\"is_error\":false}]},\"parent_tool_use_id\":null}"
  emit '{"type":"result","subtype":"success","result":"started","errors":[],"usage":{"input_tokens":1,"output_tokens":1},"session_id":"sess-bgsh"}'
  read -r stop || exit 1
  case "$stop" in *'"subtype":"stop_task"'*'"task_id":"bgsh"'*) ;; *) exit 10 ;; esac
  rid=$(printf '%s\n' "$stop" | sed 's/.*"request_id":"\([^"]*\)".*/\1/')
  emit "{\"type\":\"control_response\",\"response\":{\"subtype\":\"success\",\"request_id\":\"$rid\",\"response\":{}}}"
  emit "{\"type\":\"system\",\"subtype\":\"task_notification\",\"task_id\":\"bgsh\",\"tool_use_id\":\"toolu_dev\",\"status\":\"stopped\",\"output_file\":\"$out\"}"
  emit '{"type":"system","subtype":"background_tasks_changed","tasks":[]}'
  rm -f "$out"
  cat >/dev/null
  ;;

*scenario:interrupt*)
  emit '{"type":"system","subtype":"init","model":"claude-fable-5","tools":[],"cwd":"/tmp","session_id":"sess-int"}'
  exec sleep 30
  ;;

*'"subtype":"initialize"'*)
  if [ -f .command-fixture ]; then
    rid=$(printf '%s' "$first" | sed 's/.*"request_id":"\([^"]*\)".*/\1/')
    name=$(cat .command-fixture)
    emit "{\"type\":\"control_response\",\"response\":{\"subtype\":\"success\",\"request_id\":\"$rid\",\"response\":{\"commands\":[{\"name\":\"$name\"}]}}}"
    exec sleep 30
  fi
  rid=$(printf '%s\n' "$first" | sed 's/.*"request_id":"\([^"]*\)".*/\1/')
  emit "{\"type\":\"control_response\",\"response\":{\"subtype\":\"success\",\"request_id\":\"$rid\",\"response\":{\"commands\":[{\"name\":\"review\",\"description\":\"Review a pull request\",\"argumentHint\":\"[pr number]\"},{\"name\":\"compact\",\"description\":\"Compact the conversation\",\"argumentHint\":\"\"},{\"name\":\"\",\"description\":\"nameless: dropped\"}],\"output_style\":\"default\"}}}"
  exec sleep 30
  ;;

*scenario:resume-check*)
  resumed=none
  for arg in "$@"; do
    case "$arg" in --resume=*) resumed="${arg#--resume=}" ;; esac
  done
  case "$resumed" in
  stale-*)
    echo "No conversation found with session ID: $resumed" >&2
    emit "{\"type\":\"result\",\"subtype\":\"error_during_execution\",\"is_error\":true,\"num_turns\":0,\"session_id\":\"$resumed\",\"errors\":[\"No conversation found with session ID: $resumed\"]}"
    exit 1
    ;;
  stderr-only-*)
    echo "No conversation found with session ID: $resumed" >&2
    exit 1
    ;;
  none) sid=sess-fresh ;;
  *) sid=$resumed ;;
  esac
  emit "{\"type\":\"system\",\"subtype\":\"init\",\"model\":\"claude-fable-5\",\"tools\":[],\"cwd\":\"/tmp\",\"session_id\":\"$sid\"}"
  emit "{\"type\":\"result\",\"subtype\":\"success\",\"result\":\"resumed=$resumed\",\"usage\":{\"input_tokens\":1,\"output_tokens\":1},\"session_id\":\"$sid\"}"
  ;;

*scenario:crash-later-turn*)
  emit '{"type":"system","subtype":"init","model":"claude-fable-5","tools":[],"cwd":"/tmp","session_id":"sess-crash"}'
  emit '{"type":"result","subtype":"success","result":"first","usage":{"input_tokens":1,"output_tokens":1},"session_id":"sess-crash"}'
  read -r next || exit 1
  emit '{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"working"}}}'
  exec 1>&-
  sleep 0.05
  echo "FATAL: heap out of memory" >&2
  exit 3
  ;;

*scenario:unknown-control*)
  emit '{"type":"system","subtype":"init","model":"claude-fable-5","tools":[],"cwd":"/tmp","session_id":"sess-uc"}'
  emit '{"type":"control_request","request_id":"cr-x","request":{"subtype":"hook_callback","callback_id":"h1"}}'
  read -r reply || exit 1
  result=unanswered
  case "$reply" in
  *'"request_id":"cr-x"'*) case "$reply" in *'"subtype":"error"'*) result=answered ;; esac ;;
  esac
  emit "{\"type\":\"result\",\"subtype\":\"success\",\"result\":\"$result\",\"usage\":{\"input_tokens\":1,\"output_tokens\":1},\"session_id\":\"sess-uc\"}"
  ;;

*scenario:set-model-fails*)
  emit '{"type":"system","subtype":"init","model":"claude-sonnet-5-5","tools":[],"cwd":"/tmp","session_id":"sess-smf"}'
  emit '{"type":"result","subtype":"success","result":"first","usage":{"input_tokens":1,"output_tokens":1},"session_id":"sess-smf"}'
  read -r model || exit 1
  rid=$(printf '%s\n' "$model" | sed 's/.*"request_id":"\([^"]*\)".*/\1/')
  emit "{\"type\":\"control_response\",\"response\":{\"subtype\":\"error\",\"request_id\":\"$rid\",\"error\":\"Model not available\"}}"
  read -r prompt || exit 1
  emit "$prompt"
  emit '{"type":"result","subtype":"success","result":"second","usage":{"input_tokens":1,"output_tokens":1},"session_id":"sess-smf"}'
  read -r retry || exit 1
  case "$retry" in *'"subtype":"set_model"'*) ;; *) exit 17 ;; esac
  rid=$(printf '%s\n' "$retry" | sed 's/.*"request_id":"\([^"]*\)".*/\1/')
  emit "{\"type\":\"control_response\",\"response\":{\"subtype\":\"error\",\"request_id\":\"$rid\",\"error\":\"Model not available\"}}"
  while read -r again; do
    case "$again" in *'"type":"user"'*) break ;; esac
  done
  emit "$again"
  emit '{"type":"result","subtype":"success","result":"third","usage":{"input_tokens":1,"output_tokens":1},"session_id":"sess-smf"}'
  ;;

*scenario:grandchild*)
  sleep 300 </dev/null >/dev/null 2>&1 &
  printf '%s' "$!" > "$ZERON_TEST_PIDFILE"
  emit '{"type":"system","subtype":"init","model":"claude-fable-5","tools":[],"cwd":"/tmp","session_id":"sess-gc"}'
  emit '{"type":"result","subtype":"success","result":"done","usage":{"input_tokens":1,"output_tokens":1},"session_id":"sess-gc"}'
  ;;

*scenario:unreadable-result*)
  emit '{"type":"system","subtype":"init","model":"claude-fable-5","tools":[],"cwd":"/tmp","session_id":"sess-ur"}'
  emit '{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"half \ud83d"}}}'
  emit '{"type":"result","subtype":"success","result":"x","usage":{"input_tokens":"lots"},"session_id":"sess-ur"}'
  read -r _ || exit 0
  ;;

*scenario:error*)
  emit '{"type":"system","subtype":"init","model":"claude-fable-5","tools":[],"cwd":"/tmp","session_id":"sess-err"}'
  emit '{"type":"assistant","parent_tool_use_id":null,"message":{"content":[]},"error":"rate_limit"}'
  emit '{"type":"rate_limit_event","rate_limit_info":{"status":"rejected","rateLimitType":"five_hour"}}'
  emit '{"type":"result","subtype":"error_max_turns","errors":[],"usage":{"input_tokens":1,"output_tokens":2},"session_id":"sess-err"}'
  ;;

*)
  emit '{"type":"result","subtype":"error_during_execution","errors":["unknown scenario"],"usage":{"input_tokens":0,"output_tokens":0},"session_id":"sess-x"}'
  ;;
esac
