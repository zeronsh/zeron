use serde::{Deserialize, Serialize};

use zeron_proto::{RunRequest, UserInputAnswer};

use crate::constants::COMMAND_DEFAULT_TTL_MS;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SessionCommandKind {
    Run,
    Steer,
    Interrupt,
    RespondInput,
    CrewReport,
    ProgressCheck,
    PauseInterrupt,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SessionCommandStatus {
    Pending,
    Applied,
    Rejected,
    Expired,
    Superseded,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SessionCommandPayload {
    #[serde(rename_all = "camelCase")]
    Run {
        request: RunRequest,
        message_id: String,
        /// The engine's message this is (a crew ask, an answer…): its user
        /// entry carries it ([`crate::MessagePart::Injected`]).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        injected: Option<crate::Injected>,
    },
    #[serde(rename_all = "camelCase")]
    Steer {
        prompt: String,
        message_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        injected: Option<crate::Injected>,
    },
    Interrupt {},
    #[serde(rename_all = "camelCase")]
    RespondInput {
        request_id: String,
        answers: Vec<UserInputAnswer>,
    },
    /// A crew thread's report for this chat, an orchestrator (any device
    /// queues it; the host files it in the transcript and decides whether
    /// to wake). Hosts that predate it skip the entry.
    CrewReport {
        report: zeron_proto::orchestration::Report,
    },
    /// Someone wants this chat's progress note fresh (`progressCheck` from
    /// another device): the host writes one on its progress row, rate
    /// limited. Never reaches the chat's agent. Hosts that predate it skip
    /// the entry.
    ProgressCheck {},
    /// A board-card Pause's stop request for a thread, bound to the exact
    /// `(item_id, paused_at)` pause that issued it so the thread's host can
    /// verify the pause is still live, bind the stop to the active run under
    /// its local `queue_gate`, and ignore delayed or superseded pauses.
    /// Hosts that predate it skip the entry.
    #[serde(rename_all = "camelCase")]
    PauseInterrupt {
        item_id: String,
        paused_at: chrono::DateTime<chrono::Utc>,
    },
}

impl SessionCommandPayload {
    /// The payload without what only the engine's own deliveries may say
    /// ([`crate::Injected`]): what a caller sends never claims it.
    pub fn without_injected(self) -> Self {
        self.with_injected(None)
    }

    /// A run or steer marked as the engine's `injected` (the rest as they are).
    pub fn with_injected(mut self, mark: Option<crate::Injected>) -> Self {
        if let SessionCommandPayload::Run { injected, .. } | SessionCommandPayload::Steer { injected, .. } = &mut self {
            *injected = mark;
        }
        self
    }

    pub fn kind(&self) -> SessionCommandKind {
        match self {
            SessionCommandPayload::Run { .. } => SessionCommandKind::Run,
            SessionCommandPayload::Steer { .. } => SessionCommandKind::Steer,
            SessionCommandPayload::Interrupt {} => SessionCommandKind::Interrupt,
            SessionCommandPayload::RespondInput { .. } => SessionCommandKind::RespondInput,
            SessionCommandPayload::CrewReport { .. } => SessionCommandKind::CrewReport,
            SessionCommandPayload::ProgressCheck {} => SessionCommandKind::ProgressCheck,
            SessionCommandPayload::PauseInterrupt { .. } => SessionCommandKind::PauseInterrupt,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandBasedOn {
    pub turn_id: Option<String>,
    pub frontier: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionCommandEntry {
    pub id: String,
    pub payload: SessionCommandPayload,
    pub issued_by: String,
    pub issued_at: i64,
    #[serde(default)]
    pub based_on: Option<CommandBasedOn>,
    #[serde(default)]
    pub expires_at: Option<i64>,
    pub status: SessionCommandStatus,
    #[serde(default)]
    pub resolution: Option<String>,
}

impl SessionCommandEntry {
    pub fn kind(&self) -> SessionCommandKind {
        self.payload.kind()
    }

    pub fn effective_expiry(&self) -> i64 {
        self.expires_at
            .unwrap_or(self.issued_at + COMMAND_DEFAULT_TTL_MS)
    }
}

pub fn can_composer_cancel(entry: &SessionCommandEntry, device_id: &str) -> bool {
    entry.status == SessionCommandStatus::Pending && entry.issued_by == device_id
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandDisposition {
    Skip,
    Expired,
    Superseded,
    Execute,
}

pub struct EvaluationContext<'a> {
    pub is_processed: &'a dyn Fn(&str) -> bool,
    pub now_ms: i64,
    pub entries: &'a [SessionCommandEntry],
    pub current_turn_id: Option<&'a str>,
    pub turn_is_past: &'a dyn Fn(&str) -> bool,
}

pub fn evaluate_command(
    entry: &SessionCommandEntry,
    cx: &EvaluationContext<'_>,
) -> CommandDisposition {
    if (cx.is_processed)(&entry.id) {
        return CommandDisposition::Skip;
    }
    if cx.now_ms >= entry.effective_expiry() {
        return CommandDisposition::Expired;
    }
    let kind = entry.kind();
    if kind == SessionCommandKind::Interrupt {
        let has_newer_same_kind = cx.entries.iter().any(|other| {
            other.id != entry.id
                && other.kind() == kind
                && other.status == SessionCommandStatus::Pending
                && other.issued_at > entry.issued_at
        });
        if has_newer_same_kind {
            return CommandDisposition::Superseded;
        }
    }
    if kind == SessionCommandKind::Interrupt
        && let Some(based_on) = &entry.based_on
        && let Some(turn_id) = &based_on.turn_id
    {
        let is_current = cx.current_turn_id == Some(turn_id.as_str());
        if !is_current && (cx.turn_is_past)(turn_id) {
            return CommandDisposition::Superseded;
        }
    }
    CommandDisposition::Execute
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str, payload: SessionCommandPayload, issued_at: i64) -> SessionCommandEntry {
        SessionCommandEntry {
            id: id.into(),
            payload,
            issued_by: "device-a".into(),
            issued_at,
            based_on: None,
            expires_at: None,
            status: SessionCommandStatus::Pending,
            resolution: None,
        }
    }

    fn steer(id: &str, issued_at: i64) -> SessionCommandEntry {
        entry(
            id,
            SessionCommandPayload::Steer { injected: None,
                prompt: "go".into(),
                message_id: None,
            },
            issued_at,
        )
    }

    fn cx<'a>(
        entries: &'a [SessionCommandEntry],
        processed: &'a dyn Fn(&str) -> bool,
        turn_is_past: &'a dyn Fn(&str) -> bool,
        now_ms: i64,
        current_turn_id: Option<&'a str>,
    ) -> EvaluationContext<'a> {
        EvaluationContext {
            is_processed: processed,
            now_ms,
            entries,
            current_turn_id,
            turn_is_past,
        }
    }

    const NEVER: fn(&str) -> bool = |_| false;

    #[test]
    fn processed_commands_are_skipped() {
        let e = steer("c1", 1_000);
        let entries = vec![e.clone()];
        let processed = |id: &str| id == "c1";
        let cx = cx(&entries, &processed, &NEVER, 2_000, None);
        assert_eq!(evaluate_command(&e, &cx), CommandDisposition::Skip);
    }

    #[test]
    fn expired_commands_are_expired() {
        let e = steer("c1", 0);
        let entries = vec![e.clone()];
        let cx = cx(&entries, &NEVER, &NEVER, COMMAND_DEFAULT_TTL_MS + 1, None);
        assert_eq!(evaluate_command(&e, &cx), CommandDisposition::Expired);
    }

    #[test]
    fn newer_steer_preserves_older_pending_steer() {
        let older = steer("c1", 1_000);
        let newer = steer("c2", 2_000);
        let entries = vec![older.clone(), newer.clone()];
        let cx1 = cx(&entries, &NEVER, &NEVER, 3_000, None);
        assert_eq!(evaluate_command(&older, &cx1), CommandDisposition::Execute);
        assert_eq!(evaluate_command(&newer, &cx1), CommandDisposition::Execute);
    }

    #[test]
    fn batched_remote_steers_all_execute_once_even_with_clock_skew() {
        use std::collections::HashSet;
        for count in [2, 20, 200] {
            let entries: Vec<_> = (0..count)
                .map(|i| {
                    entry(
                        &format!("c{i}"),
                        SessionCommandPayload::Steer { injected: None,
                            prompt: format!("unique message {i}"),
                            message_id: Some(format!("m{i}")),
                        },
                        1_000 + (i * 17 % 23),
                    )
                })
                .collect();
            let mut processed = HashSet::new();
            for _ in 0..3 {
                for entry in &entries {
                    let expected = if processed.contains(&entry.id) {
                        CommandDisposition::Skip
                    } else {
                        CommandDisposition::Execute
                    };
                    let seen = |id: &str| processed.contains(id);
                    let context = cx(&entries, &seen, &NEVER, 2_000, None);
                    assert_eq!(evaluate_command(entry, &context), expected);
                    processed.insert(entry.id.clone());
                }
            }
            assert_eq!(processed.len(), count as usize);
        }
    }

    #[test]
    fn newer_interrupt_still_supersedes_older_interrupt() {
        let entries = vec![
            entry("i1", SessionCommandPayload::Interrupt {}, 1_000),
            entry("i2", SessionCommandPayload::Interrupt {}, 2_000),
        ];
        let context = cx(&entries, &NEVER, &NEVER, 3_000, None);
        assert_eq!(
            evaluate_command(&entries[0], &context),
            CommandDisposition::Superseded
        );
        assert_eq!(
            evaluate_command(&entries[1], &context),
            CommandDisposition::Execute
        );
    }

    #[test]
    fn interrupt_for_past_turn_is_superseded() {
        let mut e = entry("c1", SessionCommandPayload::Interrupt {}, 1_000);
        e.based_on = Some(CommandBasedOn {
            turn_id: Some("turn-1".into()),
            frontier: None,
        });
        let entries = vec![e.clone()];
        let past = |id: &str| id == "turn-1";
        let cx1 = cx(&entries, &NEVER, &past, 2_000, Some("turn-2"));
        assert_eq!(evaluate_command(&e, &cx1), CommandDisposition::Superseded);
        let cx2 = cx(&entries, &NEVER, &past, 2_000, Some("turn-1"));
        assert_eq!(evaluate_command(&e, &cx2), CommandDisposition::Execute);
    }

    #[test]
    fn a_command_without_injected_reads_as_before_and_one_with_it_keeps_it() {
        let old: SessionCommandPayload =
            serde_json::from_value(serde_json::json!({ "kind": "steer", "prompt": "go", "messageId": "m1" })).unwrap();
        assert_eq!(old, SessionCommandPayload::Steer { prompt: "go".into(), message_id: Some("m1".into()), injected: None });
        let json = serde_json::to_value(&old).unwrap();
        assert!(json.get("injected").is_none(), "absent, as older hosts wrote it");
        let said = SessionCommandPayload::Steer {
            prompt: "go".into(),
            message_id: Some("m1".into()),
            injected: Some(crate::Injected::scheduled()),
        };
        let json = serde_json::to_value(&said).unwrap();
        assert_eq!(json["injected"]["kind"], "scheduled");
        assert_eq!(serde_json::from_value::<SessionCommandPayload>(json).unwrap(), said);
    }

    #[test]
    fn runs_are_not_superseded_by_newer_runs() {
        let r1 = entry(
            "r1",
            SessionCommandPayload::Run { injected: None,
                request: run_request(),
                message_id: "m1".into(),
            },
            1_000,
        );
        let r2 = entry(
            "r2",
            SessionCommandPayload::Run { injected: None,
                request: run_request(),
                message_id: "m2".into(),
            },
            2_000,
        );
        let entries = vec![r1.clone(), r2.clone()];
        let cx1 = cx(&entries, &NEVER, &NEVER, 3_000, None);
        assert_eq!(evaluate_command(&r1, &cx1), CommandDisposition::Execute);
        assert_eq!(evaluate_command(&r2, &cx1), CommandDisposition::Execute);
    }

    #[test]
    fn composer_cancel_rules() {
        let e = steer("c1", 1_000);
        assert!(can_composer_cancel(&e, "device-a"));
        assert!(!can_composer_cancel(&e, "device-b"));
        let mut applied = e.clone();
        applied.status = SessionCommandStatus::Applied;
        assert!(!can_composer_cancel(&applied, "device-a"));
    }

    #[test]
    fn pause_interrupt_roundtrips_and_never_supersedes_user_stop() {
        let paused_at = chrono::DateTime::parse_from_rfc3339("2026-12-04T03:00:00.123456Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        let payload = SessionCommandPayload::PauseInterrupt {
            item_id: "card-1".into(),
            paused_at,
        };
        let encoded = serde_json::to_string(&payload).unwrap();
        let decoded: SessionCommandPayload = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, payload);
        assert_eq!(decoded.kind(), SessionCommandKind::PauseInterrupt);

        let user_stop = entry("stop-1", SessionCommandPayload::Interrupt {}, 1_000);
        let pause_stop = entry("pause-1", payload, 2_000);
        let entries = vec![user_stop.clone(), pause_stop.clone()];
        let eval_cx = cx(&entries, &NEVER, &NEVER, 3_000, None);
        assert_eq!(evaluate_command(&user_stop, &eval_cx), CommandDisposition::Execute);
        assert_eq!(evaluate_command(&pause_stop, &eval_cx), CommandDisposition::Execute);
    }

    fn run_request() -> RunRequest {
        RunRequest {
            mcp: None,
            prompt: "hello".into(),
            harness: None,
            model: None,
            reasoning: None,
            model_options: Default::default(),
            cwd: "/tmp".into(),
            sandbox: zeron_proto::SandboxLevel::WorkspaceWrite,
            auto_approve: false,
            access: Default::default(),
            plan: false,
            code_mode: false,
            zeron_mcp_only: false,
            attachments: Vec::new(),
            worktree: None,
            resume: None,
            env: Default::default(),
            extra_mcp: Vec::new(),
            system_instructions: None,
            disable_native_subagents: false,
        }
    }
}
