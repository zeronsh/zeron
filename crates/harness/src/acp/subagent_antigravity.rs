use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags};
use serde::Deserialize;
use serde_json::{Map, Value};
use uuid::Uuid;
use zeron_proto::{AgentEvent, DoneStatus, ToolCall};

use super::normalize::{
    OUTPUT_CAP, antigravity_spawn, cap_text, map_update_with_kinds, resolved_result,
};
use crate::jsonl_tail::TailReader;

#[derive(Clone, Copy, PartialEq)]
enum NativeTool {
    Spawn,
    Message,
    Manage,
}

impl NativeTool {
    fn from_title(title: &str) -> Option<Self> {
        match title.strip_prefix("Run ").unwrap_or(title) {
            "invoke_subagent" => Some(Self::Spawn),
            "send_message" => Some(Self::Message),
            "manage_subagents" => Some(Self::Manage),
            _ => None,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Handle {
    conversation_id: Uuid,
    log_absolute_uri: Option<String>,
}

impl Handle {
    fn from_text(text: &str) -> Option<Self> {
        // Some CLI versions surround the JSON object with human-readable lines.
        let mut rest = text;
        for line in text.split_inclusive('\n') {
            if line.trim_start().starts_with('{')
                && let Some(Ok(handle)) =
                    serde_json::Deserializer::from_str(rest.trim_start()).into_iter().next()
            {
                return Some(handle);
            }
            rest = &rest[line.len()..];
        }
        None
    }

    fn from_update(update: &Value) -> Option<Self> {
        let raw = &update["rawOutput"];
        let handle = match raw {
            Value::String(text) => Self::from_text(text),
            Value::Object(_) => Self::deserialize(raw).ok(),
            _ => None,
        };
        handle.or_else(|| {
            update["content"].as_array()?.iter().find_map(|block| {
                Self::from_text(block.pointer("/content/text")?.as_str()?)
            })
        })
    }

    fn transcript(&self, home: &Path) -> Option<PathBuf> {
        let relative = Path::new("antigravity-acp/brain")
            .join(self.conversation_id.to_string())
            .join(".system_generated/logs/transcript.jsonl");
        if let Some(uri) = &self.log_absolute_uri {
            let url = reqwest::Url::parse(uri).ok()?;
            if url.scheme() != "file"
                || url.host_str().is_some_and(|h| h != "localhost")
                || url.path().starts_with("//")
                || url.query().is_some()
                || url.fragment().is_some()
            {
                return None;
            }
            let from_uri = url.to_file_path().ok()?;
            if from_uri != home.join(&relative) {
                // to_file_path uses ordinary drive paths even when canonicalize
                // returns a verbatim Windows path. Normalize only the trusted path.
                let canonical = home.canonicalize().ok()?.join(&relative);
                let expected = reqwest::Url::from_file_path(canonical).ok()?.to_file_path().ok()?;
                if from_uri != expected {
                    return None;
                }
            }
        }
        Some(relative)
    }
}

// Canonicalize the configured home itself (e.g. /var on macOS), but never follow
// a redirect in a child path. Check on each read because logs may appear later.
fn contained_file(home: &Path, relative: &Path) -> Option<PathBuf> {
    let path = home.canonicalize().ok()?.join(relative);
    (path.canonicalize().ok()? == path && path.is_file()).then_some(path)
}

struct Pending {
    tool: NativeTool,
    input: Map<String, Value>,
    handle: Option<Handle>,
}

pub(super) struct AntigravityTracker {
    home: PathBuf,
    session: String,
    kinds: HashMap<String, String>,
    pending: HashMap<String, Pending>,
    resolved: HashSet<String>,
    children: HashMap<Uuid, Child>,
}

impl AntigravityTracker {
    pub(super) fn new(home: PathBuf, session: &str) -> Self {
        Self {
            home,
            session: session.to_owned(),
            kinds: Default::default(),
            pending: Default::default(),
            resolved: Default::default(),
            children: Default::default(),
        }
    }

    pub(super) fn map(&mut self, update: &Value) -> Vec<AgentEvent> {
        let id = update["toolCallId"].as_str().unwrap_or("");
        if id.is_empty()
            || !matches!(update["sessionUpdate"].as_str(), Some("tool_call" | "tool_call_update"))
        {
            return map_update_with_kinds(update, &mut self.kinds);
        }
        if self.resolved.contains(id) {
            return Vec::new();
        }
        let tool = self
            .pending
            .get(id)
            .map(|p| p.tool)
            .or_else(|| NativeTool::from_title(update["title"].as_str()?));
        let Some(tool) = tool else {
            return map_update_with_kinds(update, &mut self.kinds);
        };
        let first = !self.pending.contains_key(id);
        let pending = self.pending.entry(id.into()).or_insert_with(|| Pending {
            tool,
            input: Map::new(),
            handle: None,
        });
        let mut changed = first;
        if let Some(input) = update["rawInput"].as_object() {
            for (key, value) in input {
                if pending.input.get(key) != Some(value) {
                    pending.input.insert(key.clone(), value.clone());
                    changed = true;
                }
            }
        }

        let mut events = Vec::new();
        let result = if tool == NativeTool::Spawn {
            if let Some(handle) = Handle::from_update(update) {
                pending.handle = Some(handle);
            }
            if changed {
                events.push(AgentEvent::ToolCall {
                    id: id.into(),
                    call: antigravity_spawn(&pending.input),
                });
            }
            resolved_result(update, id.into())
        } else {
            events = map_update_with_kinds(update, &mut self.kinds);
            if matches!(events.last(), Some(AgentEvent::ToolResult { .. })) {
                events.pop()
            } else {
                None
            }
        };
        if let Some(result) = result {
            let pending = self.pending.remove(id).expect("recorded native call");
            self.kinds.remove(id);
            self.resolved.insert(id.into());
            if matches!(result, AgentEvent::ToolResult { is_error: false, .. }) {
                self.apply(id, pending, &mut events);
            }
            events.push(result);
        }
        events
    }

    fn apply(&mut self, id: &str, pending: Pending, events: &mut Vec<AgentEvent>) {
        match pending.tool {
            NativeTool::Spawn => {
                if let Some(handle) = pending.handle
                    && let Some(path) = handle.transcript(&self.home)
                    && let std::collections::hash_map::Entry::Vacant(slot) =
                        self.children.entry(handle.conversation_id)
                {
                    let child = slot.insert(Child::new(id, &self.home, path));
                    child.wake(pending.input.get("Prompt"), events);
                }
            }
            NativeTool::Message => {
                if let Some(child) = pending
                    .input
                    .get("Recipient")
                    .and_then(Value::as_str)
                    .and_then(|id| Uuid::parse_str(id).ok())
                    .and_then(|id| self.children.get_mut(&id))
                {
                    child.wake(pending.input.get("Message"), events);
                }
            }
            NativeTool::Manage => {
                let action = pending.input.get("Action").and_then(Value::as_str);
                let targets: Vec<_> = match action {
                    Some("kill_all") => self.children.keys().copied().collect(),
                    Some("kill") => pending
                        .input
                        .get("ConversationIds")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .filter_map(|v| Uuid::parse_str(v.as_str()?).ok())
                        .collect(),
                    _ => return,
                };
                for id in targets {
                    if let Some(child) = self.children.get_mut(&id).filter(|c| c.running) {
                        child.read(&self.home, events);
                        child.finish(DoneStatus::Interrupted, events);
                    }
                }
            }
        }
    }

    pub(super) fn active(&self) -> bool {
        self.children.values().any(|c| c.running)
    }

    pub(super) fn poll(&mut self, fallback: Option<DoneStatus>) -> (Vec<AgentEvent>, bool) {
        let mut events = Vec::new();
        let mut progress = false;
        // A parent may finish normally while its child is still working.
        let fallback = fallback.map(|s| match s {
            DoneStatus::Completed => DoneStatus::Interrupted,
            other => other,
        });
        if !self.active() {
            return (events, false);
        }
        let db = contained_file(&self.home, Path::new("antigravity-acp/conversation_summaries.db"))
            .and_then(|path| {
                Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).ok()
            })
            .filter(|db| db.busy_timeout(Duration::ZERO).is_ok());
        for (id, child) in self.children.iter_mut().filter(|(_, c)| c.running) {
            // The row describes the whole conversation. A DONE on a JSONL step
            // (even a planner response) only describes that one step.
            let state = db.as_ref().and_then(|db| db.query_row(
                "SELECT killed, status = 'CASCADE_RUN_STATUS_IDLE' AND NOT not_fully_idle, step_count
                 FROM conversation_summaries WHERE conversation_id = ?1 AND parent_conversation_id = ?2",
                (id.to_string(), &self.session),
                |row| Ok((row.get::<_, bool>(0)?, row.get::<_, bool>(1)?, row.get::<_, u64>(2)?)),
            ).ok());
            progress |= child.read(&self.home, &mut events);
            let outcome = match state {
                Some((true, _, _)) => Some(DoneStatus::Interrupted),
                Some((_, true, count)) if count > child.wake_floor && count == child.steps => {
                    child.last_outcome
                }
                _ => None,
            };
            if let Some(status) = outcome.or(fallback) {
                child.finish(status, &mut events);
            }
        }
        (events, progress)
    }
}

struct Child {
    parent: String,
    path: PathBuf,
    tail: TailReader,
    running: bool,
    prompt_echo: Option<String>,
    steps: u64,
    wake_floor: u64,
    last_outcome: Option<DoneStatus>,
    single_result: Option<(u64, String)>,
}

impl Child {
    fn new(parent: &str, home: &Path, path: PathBuf) -> Self {
        Self {
            parent: parent.into(),
            tail: TailReader::new(home.join(&path)),
            path,
            running: false,
            prompt_echo: None,
            steps: 0,
            wake_floor: 0,
            last_outcome: None,
            single_result: None,
        }
    }

    fn emit(&self, event: AgentEvent, events: &mut Vec<AgentEvent>) {
        events.push(AgentEvent::Subagent {
            parent_tool_use_id: self.parent.clone(),
            event: Box::new(event),
        });
    }

    fn wake(&mut self, prompt: Option<&Value>, events: &mut Vec<AgentEvent>) {
        self.running = true;
        self.wake_floor = self.steps;
        self.prompt_echo =
            prompt.and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned);
        let event = match &self.prompt_echo {
            Some(text) => AgentEvent::UserMessage { text: text.clone() },
            None => {
                AgentEvent::Steered { assistant_message_id: None, next_assistant_message_id: None }
            }
        };
        self.emit(event, events);
    }

    fn finish(&mut self, status: DoneStatus, events: &mut Vec<AgentEvent>) {
        self.running = false;
        self.emit(AgentEvent::Done { status, result: None, error: None, session_id: None }, events);
    }

    fn read(&mut self, home: &Path, events: &mut Vec<AgentEvent>) -> bool {
        if contained_file(home, &self.path).is_none() {
            return false;
        }
        let records = self.tail.read_new();
        let progress = !records.is_empty();
        for record in records {
            self.step(&record, events);
        }
        progress
    }

    fn step(&mut self, record: &Value, events: &mut Vec<AgentEvent>) {
        let Some(index) = record["step_index"].as_u64() else { return };
        self.steps = self.steps.max(index.saturating_add(1));
        let kind = record["type"].as_str();
        let status = record["status"].as_str();
        self.last_outcome = match (kind, status) {
            (Some("ERROR_MESSAGE"), _) | (Some("PLANNER_RESPONSE"), Some("ERROR")) => {
                Some(DoneStatus::Errored)
            }
            (Some("PLANNER_RESPONSE"), Some("CANCELED")) => Some(DoneStatus::Interrupted),
            (Some("PLANNER_RESPONSE"), Some("DONE"))
                if record["tool_calls"].as_array().is_none_or(Vec::is_empty) =>
            {
                Some(DoneStatus::Completed)
            }
            _ => None,
        };
        let text = record["content"].as_str().unwrap_or_default();
        match kind {
            Some("USER_INPUT") => {
                let prompt = text
                    .trim()
                    .strip_prefix("<USER_REQUEST>")
                    .and_then(|s| s.split_once("</USER_REQUEST>"))
                    .map_or(text, |(s, _)| s.trim());
                if self.prompt_echo.take().as_deref().is_none_or(|s| s.trim() != prompt.trim())
                    && !prompt.is_empty()
                {
                    self.emit(AgentEvent::UserMessage { text: prompt.into() }, events);
                }
            }
            Some("PLANNER_RESPONSE") => {
                self.prompt_echo = None;
                self.single_result = None;
                if let Some(s) = record["thinking"].as_str().filter(|s| !s.is_empty()) {
                    self.emit(AgentEvent::ReasoningDelta { text: s.into() }, events);
                }
                if !text.is_empty() {
                    self.emit(AgentEvent::TextDelta { text: text.into() }, events);
                }
                if let Some(calls) = record["tool_calls"].as_array() {
                    for (i, call) in calls.iter().enumerate() {
                        let Some(name) = call["name"].as_str() else { continue };
                        let id = format!("{}:{index}:{i}", self.parent);
                        if calls.len() == 1 {
                            self.single_result = Some((index.saturating_add(1), id.clone()));
                        }
                        self.emit(
                            AgentEvent::ToolCall {
                                id,
                                call: ToolCall::Unknown {
                                    name: name.into(),
                                    input: call.get("args").cloned(),
                                },
                            },
                            events,
                        );
                    }
                }
            }
            Some("GENERIC")
                if record["source"] == "MODEL"
                    && matches!(status, Some("DONE" | "ERROR" | "CANCELED"))
                    && self.single_result.as_ref().is_some_and(|(step, _)| *step == index) =>
            {
                // GENERIC has no call ID. Only an immediate, single-call result is unambiguous.
                let (_, id) = self.single_result.take().expect("matched step");
                self.emit(
                    AgentEvent::ToolResult {
                        id,
                        is_error: status != Some("DONE"),
                        output: Some(cap_text(text, OUTPUT_CAP)),
                        diff: None,
                        preview_paths: Vec::new(),
                        image_payloads: Vec::new(),
                        exit_code: None,
                    },
                    events,
                );
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const CHILD: &str = "12345678-1234-4321-8123-123456789abc";
    const OTHER: &str = "02000000-0000-4000-8000-000000000002";

    fn spawn(id: &str, child: &str) -> Value {
        json!({"sessionUpdate":"tool_call", "toolCallId":id, "title":"Run invoke_subagent",
            "rawInput":{"Prompt":"inspect"}, "status":"completed", "rawOutput":{"conversationId":child}})
    }

    fn path(home: &Path, child: &str) -> PathBuf {
        home.join("antigravity-acp/brain")
            .join(child)
            .join(".system_generated/logs/transcript.jsonl")
    }

    #[test]
    fn antigravity_native_handles_validate_local_file_urls_and_child_ids() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("Gemini Home");
        let expected = path(&home, CHILD);
        let url = reqwest::Url::from_file_path(&expected).unwrap();
        assert!(url.as_str().contains("%20"));
        let object = json!({"conversationId":CHILD, "logAbsoluteUri":url.as_str()});
        let wrapped =
            format!("Invoked the following subagent:\n{object:#}\nWaiting for a message.");
        for frame in [
            json!({"rawOutput":object}),
            json!({"rawOutput":object.to_string()}),
            json!({"content":[{"type":"content","content":{"type":"text","text":wrapped}}]}),
            json!({"rawOutput":{"conversationId":CHILD}}),
        ] {
            let handle = Handle::from_update(&frame).unwrap();
            assert_eq!(home.join(handle.transcript(&home).unwrap()), expected);
        }
        assert!(
            Handle::from_update(&json!({"rawOutput":{"conversationId":"../outside"}})).is_none()
        );
        for uri in [
            url.as_str().replace(CHILD, OTHER),
            url.as_str().replace("file:///", "file://server/"),
            url.as_str().replace("file:", "https:"),
            format!("{url}?other"),
            format!(
                "file:///Z:/different/antigravity-acp/brain/{CHILD}/.system_generated/logs/transcript.jsonl"
            ),
        ] {
            let handle = Handle::from_update(
                &json!({"rawOutput":{"conversationId":CHILD,"logAbsoluteUri":uri}}),
            )
            .unwrap();
            assert!(handle.transcript(&home).is_none(), "{uri}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn antigravity_native_rechecks_containment_when_a_late_log_is_replaced_by_a_symlink() {
        let home = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let mut tracker = AntigravityTracker::new(home.path().into(), "s");
        tracker.map(&spawn("tool", CHILD));
        let file = path(home.path(), CHILD);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, b"").unwrap();
        assert_eq!(tracker.poll(None), (vec![], false));
        let outside_log = outside.path().join("transcript.jsonl");
        std::fs::write(
            &outside_log,
            b"{\"type\":\"PLANNER_RESPONSE\",\"step_index\":0,\"content\":\"outside\"}\n",
        )
        .unwrap();
        std::fs::remove_file(&file).unwrap();
        std::os::unix::fs::symlink(&outside_log, &file).unwrap();
        assert_eq!(tracker.poll(None), (vec![], false));
        std::fs::remove_file(&file).unwrap();
        std::fs::remove_dir(file.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(outside.path(), file.parent().unwrap()).unwrap();
        assert_eq!(tracker.poll(None), (vec![], false));
    }

    #[test]
    fn antigravity_native_only_settles_a_current_fully_idle_child_of_this_parent() {
        let home = tempfile::tempdir().unwrap();
        let mut tracker = AntigravityTracker::new(home.path().into(), "parent");
        tracker.map(&spawn("tool", CHILD));
        let file = path(home.path(), CHILD);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(
            &file,
            b"{\"type\":\"ERROR_MESSAGE\",\"status\":\"DONE\",\"step_index\":0}\n",
        )
        .unwrap();
        assert_eq!(tracker.poll(None), (vec![], true));
        assert_eq!(tracker.poll(None), (vec![], false));
        let db = Connection::open(home.path().join("antigravity-acp/conversation_summaries.db"))
            .unwrap();
        db.execute_batch(
            "CREATE TABLE conversation_summaries (conversation_id, parent_conversation_id,
            status, not_fully_idle, killed, step_count)",
        )
        .unwrap();
        db.execute("INSERT INTO conversation_summaries VALUES (?1,'other','CASCADE_RUN_STATUS_IDLE',0,0,1)", [CHILD]).unwrap();
        assert!(tracker.poll(None).0.is_empty());
        for change in [
            "parent_conversation_id='parent', status='CASCADE_RUN_STATUS_RUNNING'",
            "status='CASCADE_RUN_STATUS_IDLE', not_fully_idle=1",
            "not_fully_idle=0, step_count=2",
        ] {
            db.execute_batch(&format!("UPDATE conversation_summaries SET {change}")).unwrap();
            assert!(tracker.poll(None).0.is_empty());
        }
        db.execute_batch("UPDATE conversation_summaries SET step_count=1").unwrap();
        assert!(matches!(&tracker.poll(None).0[..], [AgentEvent::Subagent { event, .. }]
            if matches!(**event, AgentEvent::Done {status:DoneStatus::Errored,..})));
        let wake = json!({"sessionUpdate":"tool_call","toolCallId":"wake","title":"Run send_message",
            "status":"completed","rawInput":{"Recipient":CHILD,"Message":"again"}});
        tracker.map(&wake);
        assert!(tracker.active());
        assert!(tracker.poll(None).0.is_empty(), "pre-wake idle row");
        db.execute_batch("UPDATE conversation_summaries SET killed=1").unwrap();
        assert!(matches!(&tracker.poll(None).0[..], [AgentEvent::Subagent { event, .. }]
            if matches!(**event, AgentEvent::Done {status:DoneStatus::Interrupted,..})));
    }

    #[test]
    fn antigravity_native_reads_planner_steps_and_only_pairs_unambiguous_tool_results() {
        let home = tempfile::tempdir().unwrap();
        let mut tracker = AntigravityTracker::new(home.path().into(), "s");
        let file = path(home.path(), CHILD);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        tracker.map(&spawn("t", CHILD));
        let records = [
            json!({"step_index":0,"type":"USER_INPUT","content":"<USER_REQUEST>\ninspect\n</USER_REQUEST>\n<ADDITIONAL_METADATA>"}),
            json!({"step_index":1,"type":"PLANNER_RESPONSE","thinking":"why","content":"what",
                "tool_calls":[{"name":"one","args":{"x":1}},{"name":"two","args":{"x":2}}]}),
            json!({"step_index":2,"source":"MODEL","type":"GENERIC","status":"DONE","content":"unattributed"}),
            json!({"step_index":3,"type":"PLANNER_RESPONSE","tool_calls":[{"name":"three","args":{}}]}),
            json!({"step_index":4,"source":"MODEL","type":"GENERIC","status":"ERROR","content":"failed tool"}),
            json!({"step_index":5,"type":"SYSTEM_MESSAGE","content":"[Message] progress"}),
        ];
        let text: String = records.iter().map(|r| format!("{r}\n")).collect();
        std::fs::write(file, text).unwrap();
        let (events, progress) = tracker.poll(None);
        assert!(progress);
        let inner: Vec<_> = events
            .into_iter()
            .map(|e| match e {
                AgentEvent::Subagent { parent_tool_use_id, event } if parent_tool_use_id == "t" => {
                    *event
                }
                other => panic!("{other:?}"),
            })
            .collect();
        assert!(matches!(inner.as_slice(), [
            AgentEvent::ReasoningDelta {text:why}, AgentEvent::TextDelta {text:what},
            AgentEvent::ToolCall {id:a,..}, AgentEvent::ToolCall {id:b,..}, AgentEvent::ToolCall {id:c,..},
            AgentEvent::ToolResult {id:result,is_error:true,..}
        ] if why == "why" && what == "what" && a == "t:1:0" && b == "t:1:1" && c == "t:3:0" && result == c));
        assert_eq!(tracker.poll(None), (vec![], false), "EOF is not completion or progress");
    }

    #[test]
    fn antigravity_native_split_result_opens_once_and_parent_close_cannot_claim_success() {
        let home = tempfile::tempdir().unwrap();
        let mut tracker = AntigravityTracker::new(home.path().into(), "s");
        let start =
            json!({"sessionUpdate":"tool_call","toolCallId":"t","title":"Run invoke_subagent"});
        assert!(matches!(&tracker.map(&start)[..], [AgentEvent::ToolCall { .. }]));
        let handle = json!({"sessionUpdate":"tool_call_update","toolCallId":"t","rawOutput":{"conversationId":CHILD}});
        assert!(tracker.map(&handle).is_empty());
        assert!(!tracker.active());
        let result =
            json!({"sessionUpdate":"tool_call_update","toolCallId":"t","status":"completed"});
        assert!(
            matches!(&tracker.map(&result)[..], [AgentEvent::Subagent {event,..}, AgentEvent::ToolResult {..}]
            if matches!(**event, AgentEvent::Steered {..}))
        );
        assert!(tracker.map(&start).is_empty());
        assert!(tracker.map(&result).is_empty());
        assert!(
            matches!(&tracker.poll(Some(DoneStatus::Completed)).0[..], [AgentEvent::Subagent {event,..}]
            if matches!(**event, AgentEvent::Done {status:DoneStatus::Interrupted,..}))
        );
    }

    #[test]
    fn antigravity_native_failed_calls_do_not_open_or_kill_and_kill_all_settles_once() {
        let home = tempfile::tempdir().unwrap();
        let mut tracker = AntigravityTracker::new(home.path().into(), "s");
        let mut failed = spawn("failed", CHILD);
        failed["status"] = json!("failed");
        assert!(matches!(
            &tracker.map(&failed)[..],
            [AgentEvent::ToolCall { .. }, AgentEvent::ToolResult { is_error: true, .. }]
        ));
        tracker.map(&spawn("a", CHILD));
        tracker.map(&spawn("b", OTHER));
        let mut kill = json!({"sessionUpdate":"tool_call","toolCallId":"k","title":"Run manage_subagents",
            "rawInput":{"Action":"kill_all"},"status":"failed"});
        assert!(tracker.map(&kill).iter().all(|e| !matches!(e, AgentEvent::Subagent { .. })));
        kill["status"] = json!("completed");
        kill["toolCallId"] = json!("k2");
        let killed = tracker
            .map(&kill)
            .into_iter()
            .filter_map(|e| match e {
                AgentEvent::Subagent { parent_tool_use_id, event }
                    if matches!(
                        *event,
                        AgentEvent::Done { status: DoneStatus::Interrupted, .. }
                    ) =>
                {
                    Some(parent_tool_use_id)
                }
                _ => None,
            })
            .collect::<HashSet<_>>();
        assert_eq!(killed, HashSet::from(["a".into(), "b".into()]));
        assert!(tracker.poll(Some(DoneStatus::Errored)).0.is_empty());
    }
}
