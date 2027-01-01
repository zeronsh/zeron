//! Read-only bridge from OMP's session-scoped RPC registry to Zeron's native
//! Agent tool/child-document stream. A task can launch *several* workers, so
//! its tool-call ID is an owner, never the child's document key.
use super::{LABEL, Normalizer};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use zeron_proto::{AgentEvent, DoneStatus, HarnessId, ToolCall};

pub(super) const MAX_LIVE: usize = 128;

#[derive(Default)]
pub(super) struct Workers {
    children: HashMap<String, Child>,
}
struct Child {
    key: String,
    owner: Option<String>,
    norm: Normalizer,
    // Only needed for backlog frames which overlapped the initial RPC read.
    hydrated_messages: HashSet<(String, u64)>,
    hydrated_starts: HashSet<String>,
    hydrated_ends: HashSet<String>,
}

fn field<'a>(v: &'a Value, name: &str, max: usize) -> Option<&'a str> {
    v[name]
        .as_str()
        .filter(|s| !s.trim().is_empty() && s.len() <= max)
}

fn tag(key: &str, event: AgentEvent) -> AgentEvent {
    AgentEvent::Subagent {
        parent_tool_use_id: key.into(),
        event: Box::new(event),
    }
}

fn scope_key(session: &str, id: &str, owner: Option<&str>) -> String {
    let mut hash = Sha256::new();
    for s in [session, id, owner.unwrap_or_default()] {
        hash.update((s.len() as u64).to_le_bytes());
        hash.update(s.as_bytes());
    }
    format!("omp_worker_{}", &format!("{:x}", hash.finalize())[..32])
}

fn stamp(m: &Value) -> Option<(String, u64)> {
    Some((field(m, "role", 32)?.to_owned(), m["timestamp"].as_u64()?))
}

fn user_text(message: &Value) -> Option<String> {
    let content = &message["content"];
    if let Some(s) = content.as_str() {
        return Some(s.chars().take(32768).collect()).filter(|s: &String| !s.is_empty());
    }
    let mut text = String::new();
    for block in content.as_array()? {
        if block["type"] == "text"
            && let Some(s) = block["text"].as_str()
        {
            if !text.is_empty() {
                text.push('\n');
            }
            text.extend(s.chars().take(32768usize.saturating_sub(text.len())));
        }
        if text.len() >= 32768 {
            break;
        }
    }
    (!text.is_empty()).then_some(text)
}

impl Workers {
    pub fn start(&mut self, session: &str, p: &Value) -> Vec<AgentEvent> {
        let Some(id) = field(p, "id", 512) else {
            return vec![];
        };
        if self.children.contains_key(id) || self.children.len() >= MAX_LIVE {
            return vec![];
        }
        let owner = field(p, "parentToolCallId", 1024);
        let key = scope_key(session, id, owner);
        let agent = field(p, "agent", 256);
        let description = p["description"]
            .as_str()
            .unwrap_or("")
            .trim()
            .chars()
            .take(160)
            .collect::<String>();
        let mut title = agent.unwrap_or(id).chars().take(80).collect::<String>();
        if !description.is_empty() {
            title.push_str(" · ");
            title.push_str(&description);
        }
        self.children.insert(
            id.to_owned(),
            Child {
                key: key.clone(),
                owner: owner.map(str::to_owned),
                norm: Normalizer::for_omp(LABEL),
                hydrated_messages: Default::default(),
                hydrated_starts: Default::default(),
                hydrated_ends: Default::default(),
            },
        );
        vec![
            AgentEvent::ToolCall {
                id: key.clone(),
                call: ToolCall::Unknown {
                    name: format!("Agent: {title}"),
                    input: Some(json!({"subagent_type":agent, "description":description,
                              "agentSource":field(p,"agentSource",64), "workerId":id, "parentToolCallId":owner})),
                },
            },
            // Open the real child doc even if the worker has not spoken yet.
            tag(
                &key,
                AgentEvent::SessionStarted {
                    harness: HarnessId::Omp,
                    model: String::new(),
                    tools: vec![],
                    cwd: String::new(),
                    session_id: id.into(),
                    assistant_message_id: uuid::Uuid::new_v4().to_string(),
                },
            ),
        ]
    }
    pub fn observe(&mut self, session: &str, frame: &Value) -> Vec<AgentEvent> {
        let p = &frame["payload"];
        let Some(id) = field(p, "id", 512) else {
            return vec![];
        };
        match frame["type"].as_str() {
            Some("subagent_lifecycle") if p["status"] == "started" => self.start(session, p),
            Some("subagent_lifecycle") => {
                let status = match p["status"].as_str() {
                    Some("completed") => DoneStatus::Completed,
                    Some("failed") => DoneStatus::Errored,
                    Some("aborted") => DoneStatus::Interrupted,
                    _ => return vec![],
                };
                let Some(child) = self.children.get(id) else {
                    return vec![];
                };
                if let (Some(want), Some(got)) =
                    (child.owner.as_deref(), p["parentToolCallId"].as_str())
                    && want != got
                {
                    return vec![];
                }
                self.finish(id, status, None)
            }
            Some("subagent_event") => {
                let Some(c) = self.children.get_mut(id) else {
                    return vec![];
                };
                let e = &p["event"];
                if stamp(&e["message"]).is_some_and(|stamp| c.hydrated_messages.contains(&stamp))
                    || e["toolCallId"]
                        .as_str()
                        .is_some_and(|id| match e["type"].as_str() {
                            Some("tool_execution_start") => c.hydrated_starts.contains(id),
                            Some("tool_execution_end") => c.hydrated_ends.contains(id),
                            _ => false,
                        })
                {
                    return vec![];
                }
                c.map(e)
            }
            // Progress contains cumulative/partial previews; replaying it as
            // transcript text would double every live event.
            _ => vec![],
        }
    }
    pub fn hydrate(&mut self, id: &str, messages: &[Value]) -> Vec<AgentEvent> {
        let Some(c) = self.children.get_mut(id) else {
            return vec![];
        };
        let mut events = vec![];
        for message in messages {
            if let Some(s) = stamp(message) {
                c.hydrated_messages.insert(s);
            }
            match message["role"].as_str() {
                Some("assistant") => {
                    events.extend(
                        c.map(&json!({"type":"message_start","message":{"role":"assistant"}})),
                    );
                    events.extend(c.map(&json!({"type":"message_end","message":message})));
                    for block in message["content"].as_array().into_iter().flatten() {
                        if block["type"] == "toolCall"
                            && let Some(tool) = field(block, "id", 1024)
                        {
                            c.hydrated_starts.insert(tool.to_owned());
                            events.extend(c.map(&json!({"type":"tool_execution_start","toolCallId":tool,"toolName":block["name"],"args":block["arguments"]})));
                        }
                    }
                }
                Some("toolResult") => {
                    if let Some(tool) = field(message, "toolCallId", 1024) {
                        c.hydrated_ends.insert(tool.to_owned());
                        events.extend(c.map(&json!({"type":"tool_execution_end","toolCallId":tool,"result":{"content":message["content"]},"isError":message["isError"]})));
                    }
                }
                Some("user") => {
                    events.extend(c.map(&json!({"type":"message_end","message":message})))
                }
                _ => {}
            }
        }
        events
    }
    pub fn history_unavailable(&self, id: &str) -> Vec<AgentEvent> {
        self.children.get(id).map(|c|tag(&c.key,AgentEvent::Error {
            message:"Earlier OMP worker messages were unavailable; live updates will still appear.".into()
        })).into_iter().collect()
    }
    // History overlap bookkeeping covers frames buffered before the RPC reply.
    pub fn end_hydration(&mut self) {
        for c in self.children.values_mut() {
            c.hydrated_messages.clear();
            c.hydrated_starts.clear();
            c.hydrated_ends.clear();
        }
    }
    fn finish(&mut self, id: &str, status: DoneStatus, reason: Option<&str>) -> Vec<AgentEvent> {
        let Some(c) = self.children.remove(id) else {
            return vec![];
        };
        let error = reason.map(str::to_owned).or_else(|| {
            if status == DoneStatus::Errored {
                c.norm.error
            } else {
                None
            }
        });
        vec![
            AgentEvent::ToolResult {
                id: c.key.clone(),
                is_error: status != DoneStatus::Completed,
                output: None,
                diff: None,
                preview_paths: vec![],
                image_payloads: vec![],
                exit_code: None,
            },
            tag(
                &c.key,
                AgentEvent::Done {
                    status,
                    result: None,
                    error,
                    session_id: Some(id.into()),
                },
            ),
        ]
    }
    pub fn disconnect(&mut self) -> Vec<AgentEvent> {
        self.children
            .keys()
            .cloned()
            .collect::<Vec<_>>()
            .into_iter()
            .flat_map(|id| {
                self.finish(
                    &id,
                    DoneStatus::Interrupted,
                    Some("Lost contact with this OMP worker before its final status."),
                )
            })
            .collect()
    }
}
impl Child {
    fn map(&mut self, e: &Value) -> Vec<AgentEvent> {
        let events = if e["type"] == "message_end" && e["message"]["role"] == "user" {
            user_text(&e["message"])
                .map(|text| AgentEvent::UserMessage { text })
                .into_iter()
                .collect()
        } else if matches!(
            e["type"].as_str(),
            Some(
                "message_start"
                    | "message_update"
                    | "message_end"
                    | "tool_execution_start"
                    | "tool_execution_end"
                    | "extension_error"
            )
        ) {
            self.norm.map(e)
        } else {
            vec![]
        };
        events.into_iter().map(|ev| tag(&self.key, ev)).collect()
    }
}
