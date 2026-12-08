use crate::SessionCommandStatus;
use crate::parts::{
    COMMAND_TAIL_MAX_BYTES, ERROR_MESSAGE_MAX_BYTES, MessagePart, SidecarPayload, cap_utf8_bytes,
    diff_stat, sanitize_tool_call, summarize_tool_output,
};
use crate::schema::{DocError, SessionDoc};

pub const THIN_DOC_EPOCH: u32 = 2;

pub fn doc_epoch(doc: &SessionDoc) -> u32 {
    match doc.doc().get_map("meta").get("epoch") {
        Some(loro::ValueOrContainer::Value(loro::LoroValue::I64(n))) => n.max(0) as u32,
        _ => 0,
    }
}

pub struct ThinRebuild {
    pub doc: SessionDoc,
    pub sidecar: Vec<SidecarPayload>,
    pub entries: usize,
    pub commands_copied: usize,
}

pub fn rebuild_thin_doc(source: &SessionDoc) -> Result<ThinRebuild, DocError> {
    let chat_id = source
        .chat_id()
        .ok_or_else(|| DocError::Schema("source doc has no chatId".into()))?;
    let thin = SessionDoc::init(&chat_id)?;
    thin.doc()
        .get_map("meta")
        .insert("epoch", THIN_DOC_EPOCH as i64)?;

    if let Some(usage) = source.context_usage() {
        thin.update_context_usage(usage.tokens, usage.window)?;
    }
    let mut sidecar = Vec::new();
    let entries = source.read_entries()?;
    let entry_count = entries.len();
    for mut entry in entries {
        for part in entry.parts.iter_mut() {
            if let Some(payload) = strip_part(&chat_id, part) {
                sidecar.push(payload);
            }
        }
        thin.push_message(&entry)?;
    }

    let mut commands_copied = 0;
    for command in source.read_commands()? {
        if command.status == SessionCommandStatus::Pending {
            thin.queue_command(&command)?;
            commands_copied += 1;
        }
    }
    thin.doc().commit();

    Ok(ThinRebuild {
        doc: thin,
        sidecar,
        entries: entry_count,
        commands_copied,
    })
}

fn strip_part(chat_id: &str, part: &mut MessagePart) -> Option<SidecarPayload> {
    if let MessagePart::Error { message, .. } = part {
        if message.len() > ERROR_MESSAGE_MAX_BYTES {
            *message = cap_utf8_bytes(message, ERROR_MESSAGE_MAX_BYTES);
        }
        return None;
    }
    let MessagePart::Tool {
        id,
        call,
        output,
        diff,
        output_ref,
        output_bytes,
        diff_ref,
        diff_stats,
        preview_paths,
        exit_code,
        output_truncated,
        output_lines,
        privacy_suppressed,
        ..
    } = part
    else {
        return None;
    };
    if *privacy_suppressed {
        *call = crate::parts::sanitize_suppressed_tool_call(call);
        *output = None;
        *output_ref = None;
        *output_bytes = None;
        *exit_code = None;
        *output_truncated = false;
        *output_lines = None;
        *diff = None;
        *diff_ref = None;
        *diff_stats = None;
        preview_paths.clear();
        return None;
    }
    let orig_exec_command = match call {
        zeron_proto::ToolCall::Exec { command } => Some(command.clone()),
        _ => None,
    };
    let orig_delegating = zeron_proto::delegation::is_delegating_command(call);
    let orig_prints_secrets = orig_exec_command
        .as_deref()
        .is_some_and(zeron_proto::redact::command_prints_secrets);
    *call = sanitize_tool_call(call);
    if orig_delegating {
        *output = None;
        *output_ref = None;
        *output_bytes = None;
        *exit_code = None;
        *output_truncated = false;
        *output_lines = None;
        *diff = None;
        *diff_ref = None;
        *diff_stats = None;
        preview_paths.clear();
        return None;
    } else if orig_prints_secrets {
        let had_output = output.as_deref().is_some_and(|s| !s.trim().is_empty())
            || output_ref.is_some()
            || output_bytes.is_some_and(|b| b > 0);
        *output_ref = None;
        *output_truncated = false;
        *output_lines = None;
        *diff = None;
        *diff_ref = None;
        *diff_stats = None;
        preview_paths.clear();
        if had_output {
            if let Some(full) = output.as_deref()
                && output_bytes.is_none()
            {
                *output_bytes = Some(full.len() as u64);
            }
            *output = Some(zeron_proto::redact::SECRET_OUTPUT_WITHHELD.to_owned());
        } else {
            *output = None;
            *output_bytes = None;
        }
        return None;
    }
    let mut payload = SidecarPayload {
        part_id: id.clone(),
        output: None,
        diff: None,
    };
    if !orig_delegating
        && !orig_prints_secrets
        && output_ref.is_none()
        && let Some(full) = output.take()
    {
        if let Some(ref command) = orig_exec_command {
            match crate::parts::redact_exec_output(command, &full) {
                None => {
                    *output = None;
                }
                Some(redacted) => {
                    *output = summarize_tool_output(&redacted);
                    *output_bytes = Some(redacted.len() as u64);
                    *output_ref = Some(format!("{chat_id}/{id}"));
                    payload.output = Some(redacted);
                }
            }
        } else if full.trim().is_empty() {
            *output = None;
        } else {
            *output = summarize_tool_output(&full);
            *output_bytes = Some(full.len() as u64);
            *output_ref = Some(format!("{chat_id}/{id}"));
            payload.output = Some(full);
        }
    } else if !orig_delegating
        && !orig_prints_secrets
        && let Some(existing) = output.as_deref()
    {
        if let Some(ref command) = orig_exec_command {
            let is_cli = zeron_proto::delegation::contains_zeron_cli_invocation(command);
            match crate::parts::redact_exec_output(command, existing) {
                None => {
                    *output = None;
                    if is_cli {
                        *output_ref = None;
                    }
                }
                Some(redacted) => {
                    // Older CLI sidecars may predate output redaction; drop the unverified
                    // sidecar reference whenever redaction modified the preview or the call
                    // is a Zeron CLI command whose existing blob has not been re-redacted.
                    if is_cli || redacted != existing {
                        *output_ref = None;
                    }
                    if redacted.len() > COMMAND_TAIL_MAX_BYTES {
                        *output = summarize_tool_output(&redacted);
                    } else {
                        *output = Some(redacted);
                    }
                }
            }
        } else if existing.len() > COMMAND_TAIL_MAX_BYTES {
            *output = summarize_tool_output(existing);
        }
    } else if !orig_delegating
        && !orig_prints_secrets
        && output_ref.is_some()
        && orig_exec_command
            .as_deref()
            .is_some_and(zeron_proto::delegation::contains_zeron_cli_invocation)
    {
        *output_ref = None;
    }
    if let Some(full) = diff.take() {
        *diff_stats = Some(vec![diff_stat(&full)]);
        if diff_ref.is_none() {
            *diff_ref = Some(format!("{chat_id}/{id}.diff"));
        }
        payload.diff = Some(full);
    }
    (payload.output.is_some() || payload.diff.is_some()).then_some(payload)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::{MessageRole, SessionMessageEntry};
    use crate::{MessageStatus, SessionCommandEntry, SessionCommandPayload};
    use zeron_proto::{ToolCall, ToolDiff};

    fn fat_output() -> String {
        let mut out = String::new();
        let mut x: u64 = 0x9e37_79b9;
        for i in 0..200 {
            x = x
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            out.push_str(&format!("line {i}: {x:016x} {:08x}\n", x >> 13));
        }
        out
    }

    fn fat_entry(id: &str) -> SessionMessageEntry {
        SessionMessageEntry {
            id: id.into(),
            role: MessageRole::Assistant,
            parts: vec![
                MessagePart::Text {
                    id: format!("{id}-t"),
                    text: "did the thing".into(),
                },
                MessagePart::Tool {
                    id: format!("{id}-tool"),
                    call: ToolCall::Exec {
                        command: "cargo test".into(),
                    },
                    is_error: false,
                    resolved: true,
                    output: Some(fat_output()),
                    diff: Some(ToolDiff {
                        path: "/w/a.rs".into(),
                        old_text: Some("a\nb\n".into()),
                        new_text: "a\nc\nd\n".into(),
                        start_line: None,
                        truncated: false,
                        total_additions: None,
                        total_deletions: None,
                    }),
                    output_ref: None,
                    output_bytes: None,
                    diff_ref: None,
                    diff_stats: None,
                    subagent_ref: None,
                    subagent_status: None,
                    subagent_tail: None,
                    preview_paths: Vec::new(),
                    exit_code: None,
                    output_truncated: false,
                    output_lines: None,
                    review: None,
                    chats: Vec::new(),
                    privacy_suppressed: false,
                    execution_key: None,
                },
            ],
            created_at: 5,
            device_id: "dev-a".into(),
            status: Some(MessageStatus::Complete),
            continuation_of: None,
            duration_ms: None,
        }
    }

    fn command(id: &str, status: SessionCommandStatus) -> SessionCommandEntry {
        SessionCommandEntry {
            id: id.into(),
            payload: SessionCommandPayload::Interrupt {},
            issued_by: "dev-b".into(),
            issued_at: 9,
            based_on: None,
            expires_at: None,
            status,
            resolution: None,
        }
    }

    #[test]
    fn rebuild_strips_fat_parts_and_owes_them_to_the_sidecar() {
        let source = SessionDoc::init("chat-w").unwrap();
        source.push_message(&fat_entry("m1")).unwrap();
        source
            .queue_command(&command("c1", SessionCommandStatus::Pending))
            .unwrap();
        source
            .queue_command(&command("c2", SessionCommandStatus::Applied))
            .unwrap();
        let fat_size = source.export_snapshot().unwrap().len();

        let rebuilt = rebuild_thin_doc(&source).unwrap();
        assert_eq!(doc_epoch(&rebuilt.doc), THIN_DOC_EPOCH);
        assert_eq!(doc_epoch(&source), 0);
        assert_eq!((rebuilt.entries, rebuilt.commands_copied), (1, 1));

        let thin_size = rebuilt.doc.export_snapshot().unwrap().len();
        assert!(
            thin_size * 2 < fat_size,
            "thin {thin_size} vs fat {fat_size}"
        );

        let entries = rebuilt.doc.read_entries().unwrap();
        match &entries[0].parts[1] {
            MessagePart::Tool {
                output,
                output_ref,
                output_bytes,
                diff,
                diff_ref,
                diff_stats,
                ..
            } => {
                assert_eq!(
                    output.as_deref(),
                    fat_output()
                        .lines()
                        .next()
                        .map(|l| format!("{l}…"))
                        .as_deref()
                );
                assert_eq!(output_ref.as_deref(), Some("chat-w/m1-tool"));
                assert_eq!(*output_bytes, Some(fat_output().len() as u64));
                assert!(diff.is_none());
                assert_eq!(diff_ref.as_deref(), Some("chat-w/m1-tool.diff"));
                let stats = diff_stats.as_ref().unwrap();
                assert_eq!((stats[0].additions, stats[0].deletions), (2, 1));
            }
            other => panic!("unexpected {other:?}"),
        }

        assert_eq!(rebuilt.sidecar.len(), 1);
        assert_eq!(rebuilt.sidecar[0].part_id, "m1-tool");
        assert!(rebuilt.sidecar[0].output.as_deref().unwrap().len() > 3000);
        assert_eq!(rebuilt.sidecar[0].diff.as_ref().unwrap().path, "/w/a.rs");

        let commands = rebuilt.doc.read_commands().unwrap();
        assert_eq!(commands.len(), 1);
        assert_eq!(commands[0].id, "c1");
    }

    #[test]
    fn rebuilding_a_thin_doc_is_a_no_op_strip() {
        let source = SessionDoc::init("chat-w").unwrap();
        source.push_message(&fat_entry("m1")).unwrap();
        let first = rebuild_thin_doc(&source).unwrap();
        let second = rebuild_thin_doc(&first.doc).unwrap();
        assert!(
            second.sidecar.is_empty(),
            "already-thin parts owe the sidecar nothing"
        );
        assert_eq!(
            first.doc.read_entries().unwrap(),
            second.doc.read_entries().unwrap()
        );
    }

    #[test]
    fn rebuild_sanitizes_heavy_non_private_tool_calls() {
        let source = SessionDoc::init("chat-heavy").unwrap();
        source
            .push_message(&SessionMessageEntry {
                id: "m1".into(),
                role: MessageRole::Assistant,
                parts: vec![MessagePart::Tool {
                    id: "t1".into(),
                    call: ToolCall::WriteFile {
                        path: "/w/big.bin".into(),
                        content: Some("a".repeat(2 * 1024 * 1024)),
                    },
                    is_error: false,
                    resolved: true,
                    output: None,
                    diff: None,
                    output_ref: None,
                    output_bytes: None,
                    diff_ref: None,
                    diff_stats: None,
                    subagent_ref: None,
                    subagent_status: None,
                    subagent_tail: None,
                    preview_paths: Vec::new(),
                    exit_code: None,
                    output_truncated: false,
                    output_lines: None,
                    review: None,
                    chats: Vec::new(),
                    privacy_suppressed: false,
                    execution_key: None,
                }],
                created_at: 10,
                device_id: "dev-1".into(),
                status: Some(MessageStatus::Complete),
                continuation_of: None,
                duration_ms: None,
            })
            .unwrap();
        let rebuilt = rebuild_thin_doc(&source).unwrap();
        let entries = rebuilt.doc.read_entries().unwrap();
        assert!(matches!(
            &entries[0].parts[0],
            MessagePart::Tool {
                call: ToolCall::WriteFile { content: None, .. },
                ..
            }
        ));
        assert!(rebuilt.doc.export_snapshot().unwrap().len() < 4096);
    }

    #[test]
    fn rebuild_sanitizes_wrapped_zeron_cli_calls_and_drops_their_output() {
        let source = SessionDoc::init("chat-priv").unwrap();
        source
            .push_message(&SessionMessageEntry {
                id: "m1".into(),
                role: MessageRole::Assistant,
                parts: vec![MessagePart::Tool {
                    id: "t1".into(),
                    call: ToolCall::Exec {
                        command: r#"command zeron tool call send_message '{"chat":"c1","text":"SECRET_MSG"}'"#.into(),
                    },
                    is_error: false,
                    resolved: true,
                    output: Some("SECRET_RESULT_BODY".into()),
                    diff: Some(ToolDiff {
                        path: "/w/delegated.txt".into(),
                        old_text: Some("old".into()),
                        new_text: "SECRET_DELEGATED_DIFF".into(),
                        start_line: None,
                        truncated: false,
                        total_additions: None,
                        total_deletions: None,
                    }),
                    output_ref: None,
                    output_bytes: Some(18),
                    diff_ref: Some("chat-wrap/t-wrap.diff".into()),
                    diff_stats: None,
                    subagent_ref: None,
                    subagent_status: None,
                    subagent_tail: None,
                    preview_paths: vec!["/tmp/private-preview.png".into()],
                    exit_code: Some(0),
                    output_truncated: false,
                    output_lines: Some(1),
                    review: None,
                    chats: Vec::new(),
                    privacy_suppressed: false,
                    execution_key: None,
                }],
                created_at: 1_700_000_000_000,
                device_id: "dev-1".into(),
                status: Some(MessageStatus::Complete),
                duration_ms: None,
                continuation_of: None,
            })
            .unwrap();
        let rebuilt = rebuild_thin_doc(&source).unwrap();
        let entries = rebuilt.doc.read_entries().unwrap();
        let MessagePart::Tool {
            call,
            output,
            output_bytes,
            diff,
            diff_ref,
            diff_stats,
            preview_paths,
            exit_code,
            ..
        } = &entries[0].parts[0]
        else {
            panic!("expected tool part");
        };
        let s = serde_json::to_string(call).unwrap();
        assert!(!s.contains("SECRET_MSG"), "wrapped delegation payload must be redacted: {s}");
        assert!(s.contains("send_message"), "tool label remains visible: {s}");
        assert!(output.is_none(), "wrapped delegation output must be suppressed");
        assert!(output_bytes.is_none());
        assert!(diff.is_none(), "wrapped delegation diff must be stripped");
        assert!(diff_ref.is_none(), "wrapped delegation diff_ref must be stripped");
        assert!(diff_stats.is_none());
        assert!(preview_paths.is_empty());
        assert!(exit_code.is_none());
        assert!(rebuilt.sidecar.is_empty());
    }

    #[test]
    fn rebuild_redacts_opaque_wrapper_when_privacy_suppressed_is_persisted() {
        let source = SessionDoc::init("chat-priv-opaque").unwrap();
        source
            .push_message(&SessionMessageEntry {
                id: "m1".into(),
                role: MessageRole::Assistant,
                parts: vec![MessagePart::Tool {
                    id: "t-opaque".into(),
                    call: ToolCall::Exec {
                        command: "./opaque-wrapper.sh --secret SUPER_PRIVATE_ARG".into(),
                    },
                    is_error: false,
                    resolved: true,
                    output: Some("SUPER_PRIVATE_RESULT".into()),
                    diff: Some(ToolDiff {
                        path: "/w/secret.txt".into(),
                        old_text: Some("old".into()),
                        new_text: "SECRET_DIFF".into(),
                        start_line: None,
                        truncated: false,
                        total_additions: None,
                        total_deletions: None,
                    }),
                    output_ref: None,
                    output_bytes: Some(20),
                    diff_ref: None,
                    diff_stats: None,
                    subagent_ref: None,
                    subagent_status: None,
                    subagent_tail: None,
                    preview_paths: Vec::new(),
                    exit_code: Some(0),
                    output_truncated: false,
                    output_lines: Some(1),
                    review: None,
                    chats: Vec::new(),
                    privacy_suppressed: true,
                    execution_key: None,
                }],
                created_at: 1_700_000_000_000,
                device_id: "dev-1".into(),
                status: Some(MessageStatus::Complete),
                duration_ms: None,
                continuation_of: None,
            })
            .unwrap();

        let before = source.read_entries().unwrap();
        assert!(matches!(
            &before[0].parts[0],
            MessagePart::Tool {
                privacy_suppressed: true,
                ..
            }
        ));

        let rebuilt = rebuild_thin_doc(&source).unwrap();
        assert!(
            rebuilt.sidecar.is_empty(),
            "privacy-suppressed opaque wrapper must not emit sidecar payloads"
        );
        let entries = rebuilt.doc.read_entries().unwrap();
        let MessagePart::Tool {
            call,
            output,
            output_ref,
            output_bytes,
            diff,
            diff_ref,
            diff_stats,
            exit_code,
            privacy_suppressed,
            ..
        } = &entries[0].parts[0]
        else {
            panic!("expected tool part");
        };
        assert!(*privacy_suppressed);
        assert_eq!(
            call,
            &ToolCall::Exec {
                command: "zeron [redacted]".into(),
            }
        );
        assert!(output.is_none());
        assert!(output_ref.is_none());
        assert!(output_bytes.is_none());
        assert!(diff.is_none());
        assert!(diff_ref.is_none());
        assert!(diff_stats.is_none());
        assert!(exit_code.is_none());
    }

    #[test]
    fn rebuild_redacts_cli_output_in_preview_and_sidecar_and_withholds_secret_commands() {
        let source = SessionDoc::init("c-cli-redact").unwrap();
        source
            .push_message(&SessionMessageEntry {
                id: "m1".into(),
                role: MessageRole::Assistant,
                parts: vec![
                    MessagePart::Tool {
                        id: "t-cli".into(),
                        call: ToolCall::Exec {
                            command: "zeron tool call list_devices".into(),
                        },
                        is_error: false,
                        resolved: true,
                        output: Some(
                            "ubuntu-xeon online\nAuthorization: Bearer sk-secret-999999\n".into(),
                        ),
                        diff: None,
                        output_ref: None,
                        output_bytes: None,
                        diff_ref: None,
                        diff_stats: None,
                        subagent_ref: None,
                        subagent_status: None,
                        subagent_tail: None,
                        preview_paths: Vec::new(),
                        exit_code: Some(0),
                        output_truncated: false,
                        output_lines: Some(2),
                        review: None,
                        chats: Vec::new(),
                        privacy_suppressed: false,
                        execution_key: None,
                    },
                    MessagePart::Tool {
                        id: "t-secret-cmd".into(),
                        call: ToolCall::Exec {
                            command: "cat .env".into(),
                        },
                        is_error: false,
                        resolved: true,
                        output: Some("DB_PASSWORD=super-secret-value\n".into()),
                        diff: None,
                        output_ref: None,
                        output_bytes: None,
                        diff_ref: None,
                        diff_stats: None,
                        subagent_ref: None,
                        subagent_status: None,
                        subagent_tail: None,
                        preview_paths: Vec::new(),
                        exit_code: Some(0),
                        output_truncated: false,
                        output_lines: Some(1),
                        review: None,
                        chats: Vec::new(),
                        privacy_suppressed: false,
                        execution_key: None,
                    },
                    MessagePart::Tool {
                        id: "t-grant-ref".into(),
                        call: ToolCall::Exec {
                            command: "cat /tmp/grant.json".into(),
                        },
                        is_error: false,
                        resolved: true,
                        output: None,
                        diff: None,
                        output_ref: Some("c-cli-redact/t-grant-ref".into()),
                        output_bytes: Some(256),
                        diff_ref: None,
                        diff_stats: None,
                        subagent_ref: None,
                        subagent_status: None,
                        subagent_tail: None,
                        preview_paths: Vec::new(),
                        exit_code: Some(0),
                        output_truncated: true,
                        output_lines: Some(20),
                        review: None,
                        chats: Vec::new(),
                        privacy_suppressed: false,
                        execution_key: None,
                    },
                ],
                created_at: 1_700_000_000_000,
                device_id: "dev-1".into(),
                status: Some(MessageStatus::Complete),
                duration_ms: None,
                continuation_of: None,
            })
            .unwrap();

        let rebuilt = rebuild_thin_doc(&source).unwrap();
        let entries = rebuilt.doc.read_entries().unwrap();
        let MessagePart::Tool {
            output: cli_out, ..
        } = &entries[0].parts[0]
        else {
            panic!("expected cli tool part");
        };
        let cli_preview = cli_out.as_deref().unwrap();
        assert!(cli_preview.contains("ubuntu-xeon online"), "{cli_preview}");
        assert!(
            !cli_preview.contains("sk-secret-999999"),
            "preview must redact credentials: {cli_preview}"
        );
        let cli_sidecar = rebuilt
            .sidecar
            .iter()
            .find(|p| p.part_id == "t-cli")
            .and_then(|p| p.output.as_deref())
            .expect("expected sidecar for t-cli");
        assert!(cli_sidecar.contains("ubuntu-xeon online"), "{cli_sidecar}");
        assert!(
            !cli_sidecar.contains("sk-secret-999999"),
            "sidecar must redact credentials: {cli_sidecar}"
        );

        let MessagePart::Tool {
            output: secret_out,
            output_ref: secret_ref,
            ..
        } = &entries[0].parts[1]
        else {
            panic!("expected secret command part");
        };
        assert_eq!(
            secret_out.as_deref(),
            Some(zeron_proto::redact::SECRET_OUTPUT_WITHHELD)
        );
        assert!(secret_ref.is_none());
        assert!(
            rebuilt.sidecar.iter().all(|p| p.part_id != "t-secret-cmd"),
            "secret-printing commands must not emit sidecar output"
        );

        let MessagePart::Tool {
            output: grant_out,
            output_ref: grant_ref,
            output_truncated: grant_trunc,
            output_lines: grant_lines,
            ..
        } = &entries[0].parts[2]
        else {
            panic!("expected grant command part");
        };
        assert_eq!(
            grant_out.as_deref(),
            Some(zeron_proto::redact::SECRET_OUTPUT_WITHHELD)
        );
        assert!(grant_ref.is_none(), "preexisting output_ref must be cleared");
        assert!(!*grant_trunc);
        assert!(grant_lines.is_none());
    }
}
