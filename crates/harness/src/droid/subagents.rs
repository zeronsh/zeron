use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::{Path, PathBuf},
    time::Duration,
};

use serde_json::Value;
use tokio::time::Instant;
use zeron_proto::{AgentEvent, DoneStatus};

use super::history::HistoryReader;
use super::normalize::{Normalizer, string, tool_call};

pub(super) const POLL: Duration = Duration::from_millis(250);
const LOCATE_FOR: Duration = Duration::from_secs(10);
const QUIET: Duration = Duration::from_millis(500);
const DRAIN_LIMIT: Duration = Duration::from_secs(5);

pub(super) struct Subagents {
    root: PathBuf,
    parent: String,
    live: HashMap<String, Child>,
    settled: HashSet<String>,
}

struct Child {
    tool: String,
    transcript: Transcript,
    ended: Option<Ended>,
}

#[derive(Clone, Copy)]
struct Ended {
    status: DoneStatus,
    at: Instant,
}

enum Transcript {
    Awaited {
        until: Instant,
    },
    History {
        reader: HistoryReader,
        bound: bool,
        shown: HashSet<String>,
        tools: Normalizer,
        grew: Instant,
    },
    Wire(Wire),
    Absent,
}

impl Subagents {
    pub fn take(&mut self) -> Self {
        Self {
            root: self.root.clone(),
            parent: self.parent.clone(),
            live: std::mem::take(&mut self.live),
            settled: std::mem::take(&mut self.settled),
        }
    }

    pub fn new(env: &BTreeMap<String, String>, cwd: &str, parent: &str) -> Self {
        let home = env
            .get("FACTORY_HOME_OVERRIDE")
            .filter(|home| !home.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                crate::model_context::root(
                    "FACTORY_HOME_OVERRIDE",
                    crate::executable::home_or_current_dir(),
                )
            });
        Self {
            root: Path::new(cwd).join(home).join(".factory/sessions"),
            parent: parent.into(),
            live: HashMap::new(),
            settled: HashSet::new(),
        }
    }

    pub fn pending(&self) -> usize {
        self.live.len()
    }

    pub fn start(&mut self, id: &str, tool: &str, prompt: &str) -> Vec<AgentEvent> {
        if id.is_empty()
            || tool.is_empty()
            || self.live.contains_key(id)
            || self.settled.contains(id)
        {
            return vec![];
        }
        let transcript = if uuid::Uuid::parse_str(id).is_ok() {
            Transcript::Awaited {
                until: Instant::now() + LOCATE_FOR,
            }
        } else {
            Transcript::Absent
        };
        self.live.insert(
            id.into(),
            Child {
                tool: tool.into(),
                transcript,
                ended: None,
            },
        );
        vec![tag(
            tool,
            AgentEvent::UserMessage {
                text: prompt.into(),
            },
        )]
    }

    pub fn progress(&mut self, update: &Value) -> Vec<AgentEvent> {
        let id = string(update, "subagentSessionId");
        let Some(child) = self.live.get_mut(id).filter(|child| child.ended.is_none()) else {
            return vec![];
        };
        let mut events = child.read(&self.root, &self.parent, id);
        events.extend(child.wire(update));
        events
            .into_iter()
            .map(|event| tag(&child.tool, event))
            .collect()
    }

    pub fn settle(&mut self, id: &str, status: &str) -> Vec<AgentEvent> {
        if let Some(child) = self.live.get_mut(id).filter(|child| child.ended.is_none()) {
            child.ended = Some(Ended {
                status: match status {
                    "completed" => DoneStatus::Completed,
                    "cancelled" => DoneStatus::Interrupted,
                    _ => DoneStatus::Errored,
                },
                at: Instant::now(),
            });
        }
        self.poll()
    }

    pub fn poll(&mut self) -> Vec<AgentEvent> {
        let mut events = vec![];
        self.live.retain(|id, child| {
            events.extend(
                child
                    .read(&self.root, &self.parent, id)
                    .into_iter()
                    .map(|event| tag(&child.tool, event)),
            );
            let Some(ended) = child.ended.filter(|ended| child.drained(ended.at)) else {
                return true;
            };
            events.push(tag(&child.tool, done(id, ended.status)));
            self.settled.insert(id.clone());
            false
        });
        events
    }

    pub fn close(&mut self, status: DoneStatus) -> Vec<AgentEvent> {
        let mut events = self.poll();
        for (id, child) in self.live.drain() {
            let status = child.ended.map_or(status, |ended| ended.status);
            events.push(tag(&child.tool, done(&id, status)));
            self.settled.insert(id);
        }
        events
    }
}

impl Child {
    fn read(&mut self, root: &Path, parent: &str, id: &str) -> Vec<AgentEvent> {
        if let Transcript::Awaited { until } = self.transcript {
            let file = std::fs::read_dir(root)
                .ok()
                .into_iter()
                .flatten()
                .flatten()
                .map(|entry| entry.path().join(format!("{id}.jsonl")))
                .find_map(|path| HistoryReader::open(path).ok());
            self.transcript = match file {
                Some(reader) => Transcript::History {
                    reader,
                    bound: false,
                    shown: HashSet::new(),
                    tools: Normalizer::default(),
                    grew: Instant::now(),
                },
                None if Instant::now() > until => Transcript::Absent,
                None => return vec![],
            };
        }
        let Transcript::History {
            reader,
            bound,
            shown,
            tools,
            grew,
        } = &mut self.transcript
        else {
            return vec![];
        };
        let before = reader.position();
        let Ok((reset, records)) = reader.read() else {
            return vec![];
        };
        if reset {
            *bound = false;
            *tools = Normalizer::default();
        }
        if reader.position() != before {
            *grew = Instant::now();
        }
        let mut events = vec![];
        for record in records {
            if !*bound {
                if record["type"] == "session_start" {
                    if record["id"] != id
                        || record["callingSessionId"] != parent
                        || record["callingToolUseId"] != self.tool
                    {
                        self.transcript = Transcript::Absent;
                        return vec![];
                    }
                    *bound = true;
                }
                continue;
            }
            let message_id = string(&record, "id");
            if record["type"] != "message" || message_id.is_empty() {
                continue;
            }
            let replay = !shown.insert(message_id.into());
            let message = &record["message"];
            for block in message["content"].as_array().into_iter().flatten() {
                if replay {
                    if message["role"] == "assistant" && block["type"] == "tool_use" {
                        let _ = tools.tool_call(block);
                    }
                    continue;
                }
                events.extend(match (string(message, "role"), string(block, "type")) {
                    ("assistant", "text") if !string(block, "text").is_empty() => {
                        Some(AgentEvent::TextDelta {
                            text: format!("{}\n\n", string(block, "text")),
                        })
                    }
                    ("assistant", "thinking") if !string(block, "thinking").is_empty() => {
                        Some(AgentEvent::ReasoningDelta {
                            text: string(block, "thinking").into(),
                        })
                    }
                    ("assistant", "tool_use") => tools.tool_call(block),
                    ("user", "tool_result") => tools.tool_result(
                        string(block, "tool_use_id"),
                        &block["content"],
                        block["is_error"].as_bool().unwrap_or(false),
                    ),
                    _ => None,
                });
            }
        }
        events
    }

    fn wire(&mut self, update: &Value) -> Vec<AgentEvent> {
        match &mut self.transcript {
            Transcript::History { bound: true, .. } => vec![],
            Transcript::Wire(wire) => wire.progress(update),
            _ => {
                let mut wire = Wire::default();
                let events = wire.progress(update);
                if !events.is_empty() {
                    self.transcript = Transcript::Wire(wire);
                }
                events
            }
        }
    }

    fn drained(&self, ended: Instant) -> bool {
        let quiet_since = match &self.transcript {
            Transcript::Wire(_) | Transcript::Absent => return true,
            Transcript::Awaited { .. } => ended,
            Transcript::History { grew, .. } => ended.max(*grew),
        };
        quiet_since.elapsed() >= QUIET || ended.elapsed() >= DRAIN_LIMIT
    }
}

#[derive(Default)]
struct Wire {
    last: Value,
    message: String,
    open: Vec<WireTool>,
    tools: usize,
}

struct WireTool {
    name: String,
    parameters: Value,
    id: String,
}

impl Wire {
    fn progress(&mut self, update: &Value) -> Vec<AgentEvent> {
        if self.last == *update {
            return vec![];
        }
        self.last = update.clone();
        match string(update, "type") {
            "message" => {
                let text = string(update, "text");
                let delta = text
                    .strip_prefix(&self.message)
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("\n\n{text}"));
                self.message = text.into();
                if delta.is_empty() {
                    vec![]
                } else {
                    vec![AgentEvent::TextDelta { text: delta }]
                }
            }
            "tool_call" => {
                let name = string(update, "toolName");
                if name.is_empty() {
                    return vec![];
                }
                let id = format!("droid-progress-{}", self.tools);
                self.tools += 1;
                let parameters = update["parameters"].clone();
                let call = tool_call(name, &parameters);
                self.open.push(WireTool {
                    name: name.into(),
                    parameters,
                    id: id.clone(),
                });
                vec![AgentEvent::ToolCall { id, call }]
            }
            "tool_result" => {
                let Some(index) = self.open.iter().position(|tool| {
                    tool.name == string(update, "toolName")
                        && tool.parameters == update["parameters"]
                }) else {
                    return vec![];
                };
                let output = update["fullOutput"]
                    .as_str()
                    .or_else(|| update["details"].as_str())
                    .unwrap_or_else(|| string(update, "text"));
                vec![AgentEvent::ToolResult {
                    id: self.open.remove(index).id,
                    is_error: matches!(string(update, "status"), "error" | "failed"),
                    output: zeron_proto::command_output_cap(output),
                    diff: None,
                    exit_code: update["exitCode"].as_i64().and_then(|n| n.try_into().ok()),
                    preview_paths: Vec::new(),
                    image_payloads: Vec::new(),
                }]
            }
            "error" => vec![AgentEvent::Error {
                message: string(update, "error").into(),
            }],
            _ => vec![],
        }
    }
}

fn tag(tool: &str, event: AgentEvent) -> AgentEvent {
    AgentEvent::Subagent {
        parent_tool_use_id: tool.into(),
        event: Box::new(event),
    }
}

fn done(id: &str, status: DoneStatus) -> AgentEvent {
    AgentEvent::Done {
        status,
        result: None,
        error: None,
        session_id: Some(id.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Write as _;

    const CHILD: &str = "11111111-1111-4111-8111-111111111111";

    fn feed(root: &Path) -> Subagents {
        Subagents::new(
            &BTreeMap::from([("FACTORY_HOME_OVERRIDE".into(), root.display().to_string())]),
            "/unused",
            "parent",
        )
    }

    fn history(root: &Path, parent: &str, tool: &str) -> std::fs::File {
        let project = root.join(".factory/sessions/worktree");
        std::fs::create_dir_all(&project).unwrap();
        let mut file = std::fs::File::create(project.join(format!("{CHILD}.jsonl"))).unwrap();
        writeln!(file, "{}", json!({"type":"session_start","id":CHILD,"callingSessionId":parent,"callingToolUseId":tool})).unwrap();
        file
    }

    #[test]
    fn droid_child_headers_gate_content_and_path_ids_never_become_paths() {
        for (parent, tool) in [("other-parent", "task"), ("parent", "other-task")] {
            let root = tempfile::tempdir().unwrap();
            let mut feed = feed(root.path());
            let mut file = history(root.path(), parent, tool);
            writeln!(file, "{}", json!({"type":"message","id":"private","message":{"role":"assistant","content":[{"type":"text","text":"FOREIGN"}]}})).unwrap();
            feed.start(CHILD, "task", "prompt");
            assert!(feed.poll().is_empty());
            assert!(feed.start(CHILD, "other-task", "other prompt").is_empty());
            assert!(feed.settle("unknown", "failed").is_empty());
            assert_eq!(feed.pending(), 1);
            assert!(matches!(feed.close(DoneStatus::Interrupted).as_slice(),
                [AgentEvent::Subagent { parent_tool_use_id, event }] if parent_tool_use_id == "task"
                && matches!(event.as_ref(), AgentEvent::Done { status: DoneStatus::Interrupted, .. })));
            assert!(feed.close(DoneStatus::Errored).is_empty());
            assert!(feed.start(CHILD, "task", "prompt").is_empty());
        }
        let root = tempfile::tempdir().unwrap();
        let mut feed = feed(root.path());
        feed.start("../escape", "task", "prompt");
        assert!(feed.poll().is_empty());
        assert!(matches!(
            feed.live["../escape"].transcript,
            Transcript::Absent
        ));
    }

    #[test]
    fn droid_child_revalidates_replaced_or_truncated_histories() {
        for replace in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let mut feed = feed(root.path());
            let path = root
                .path()
                .join(".factory/sessions/worktree")
                .join(format!("{CHILD}.jsonl"));
            let write_message = |file: &mut std::fs::File, id, text| {
                writeln!(file, "{}", json!({"type":"message","id":id,"message":{"role":"assistant","content":[{"type":"text","text":text}]}})).unwrap();
            };
            let mut file = history(root.path(), "parent", "task");
            write_message(&mut file, "m1", "first");
            feed.start(CHILD, "task", "prompt");
            assert_eq!(
                feed.poll(),
                vec![tag(
                    "task",
                    AgentEvent::TextDelta {
                        text: "first\n\n".into()
                    }
                )]
            );
            drop(file);
            if replace {
                std::fs::rename(&path, path.with_extension("old")).unwrap();
            }
            let mut foreign = history(root.path(), "other-parent", "task");
            write_message(&mut foreign, "m2", "FOREIGN");
            write_message(&mut foreign, "m3", "FOREIGN");
            assert!(feed.poll().is_empty());
        }
    }

    #[cfg(unix)]
    #[test]
    fn droid_same_child_replay_keeps_open_tool_results() {
        let root = tempfile::tempdir().unwrap();
        let mut feed = feed(root.path());
        let path = root
            .path()
            .join(".factory/sessions/worktree")
            .join(format!("{CHILD}.jsonl"));
        let call = json!({"type":"message","id":"m1","message":{"role":"assistant","content":[{"type":"tool_use","id":"tool-1","name":"Read","input":{"file_path":"file"}}]}});
        let result = json!({"type":"message","id":"m2","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"tool-1","content":"answer"}]}});
        writeln!(history(root.path(), "parent", "task"), "{call}").unwrap();
        feed.start(CHILD, "task", "prompt");
        assert!(
            matches!(feed.poll().as_slice(), [AgentEvent::Subagent { event, .. }] if matches!(event.as_ref(), AgentEvent::ToolCall { id, .. } if id == "tool-1"))
        );
        std::fs::rename(&path, path.with_extension("old")).unwrap();
        writeln!(history(root.path(), "parent", "task"), "{call}\n{result}").unwrap();
        assert!(
            matches!(feed.poll().as_slice(), [AgentEvent::Subagent { event, .. }] if matches!(event.as_ref(), AgentEvent::ToolResult { id, output: Some(output), .. } if id == "tool-1" && output == "answer"))
        );
        assert!(feed.poll().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn droid_child_drains_partial_growth_but_not_forever() {
        let root = tempfile::tempdir().unwrap();
        let mut feed = feed(root.path());
        let mut file = history(root.path(), "parent", "task");
        feed.start(CHILD, "task", "prompt");
        feed.poll();
        assert!(feed.settle(CHILD, "completed").is_empty());
        let started = Instant::now();
        while started.elapsed() < DRAIN_LIMIT {
            tokio::time::advance(QUIET).await;
            write!(file, " ").unwrap();
            let events = feed.poll();
            if started.elapsed() < DRAIN_LIMIT {
                assert!(events.is_empty());
                assert_eq!(feed.pending(), 1);
            } else {
                assert!(
                    matches!(events.as_slice(), [AgentEvent::Subagent { event, .. }]
                    if matches!(event.as_ref(), AgentEvent::Done { status: DoneStatus::Completed, .. }))
                );
            }
        }
        assert_eq!(feed.pending(), 0);
        assert!(feed.poll().is_empty());
    }

    #[test]
    fn droid_wire_fallback_correlates_tools_and_ignores_transcript_replays() {
        let root = tempfile::tempdir().unwrap();
        let mut feed = feed(root.path());
        feed.start(CHILD, "task", "prompt");
        let update = |kind, name, path| json!({"type":kind,"subagentSessionId":CHILD,"toolName":name,"parameters":{"file_path":path}});
        let read = update("tool_call", "Read", "a.txt");
        assert!(
            matches!(feed.progress(&read).as_slice(), [AgentEvent::Subagent { event, .. }]
            if matches!(event.as_ref(), AgentEvent::ToolCall { id, .. } if id == "droid-progress-0"))
        );
        assert!(feed.progress(&read).is_empty());
        feed.progress(&update("tool_call", "Read", "b.txt"));
        let mut result = update("tool_result", "Read", "b.txt");
        result["fullOutput"] = json!("whole output");
        result["details"] = json!("summary");
        result["status"] = json!("failed");
        assert!(
            matches!(feed.progress(&result).as_slice(), [AgentEvent::Subagent { event, .. }]
            if matches!(event.as_ref(), AgentEvent::ToolResult { id, output:Some(output), is_error:true, .. }
                if id == "droid-progress-1" && output == "whole output"))
        );
        let mut file = history(root.path(), "parent", "task");
        writeln!(file, "{}", json!({"type":"message","id":"m","message":{"role":"assistant","content":[{"type":"text","text":"replay"}]}})).unwrap();
        assert!(feed.poll().is_empty());
        for text in ["Hello", "Hello world", "Hello world"] {
            feed.progress(&json!({"type":"message","subagentSessionId":CHILD,"text":text}));
        }
        let ended = feed.settle(CHILD, "cancelled");
        assert!(
            matches!(ended.as_slice(), [AgentEvent::Subagent { event, .. }]
            if matches!(event.as_ref(), AgentEvent::Done { status: DoneStatus::Interrupted, .. }))
        );
        assert!(feed.progress(&read).is_empty());
    }

    #[test]
    fn droid_status_only_progress_does_not_disable_the_full_transcript() {
        let root = tempfile::tempdir().unwrap();
        let mut feed = feed(root.path());
        feed.start(CHILD, "task", "prompt");
        assert!(
            feed.progress(
                &json!({"type":"status","subagentSessionId":CHILD,"text":"Reading task output"})
            )
            .is_empty()
        );
        let mut file = history(root.path(), "parent", "task");
        writeln!(file, "{}", json!({"type":"message","id":"m","message":{"role":"assistant","content":[{"type":"text","text":"answer"}]}})).unwrap();
        assert_eq!(
            feed.poll(),
            vec![tag(
                "task",
                AgentEvent::TextDelta {
                    text: "answer\n\n".into()
                }
            )]
        );
        assert!(
            feed.progress(&json!({"type":"message","subagentSessionId":CHILD,"text":"answer"}))
                .is_empty()
        );
    }
}
