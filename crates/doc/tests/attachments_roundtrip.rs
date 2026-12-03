//! Round 17 probe: RunRequest.attachments must survive the command ledger's
//! loro round trip.

use zeron_doc::{SessionCommandEntry, SessionCommandPayload, SessionCommandStatus, SessionDoc};

#[test]
fn run_request_attachments_survive_command_round_trip() {
    let doc = SessionDoc::init("chat-1").unwrap();
    let request = zeron_proto::RunRequest {
        mcp: None,
        prompt: "p".into(),
        harness: None,
        model: None,
        reasoning: None,
        model_options: Default::default(),
        cwd: "/tmp".into(),
        sandbox: zeron_proto::SandboxLevel::WorkspaceWrite,
        auto_approve: true,
        access: Default::default(),
        plan: false,
        code_mode: false,
        zeron_mcp_only: false,
        attachments: vec!["/tmp/a.png".into()],
        worktree: None,
        resume: None,
        env: Default::default(),
        extra_mcp: Vec::new(),
        system_instructions: None,
        disable_native_subagents: false,
    };
    doc.queue_command(&SessionCommandEntry {
        id: "c1".into(),
        payload: SessionCommandPayload::Run { injected: None,
            request,
            message_id: "m1".into(),
        },
        issued_by: "d".into(),
        issued_at: 1,
        based_on: None,
        expires_at: None,
        status: SessionCommandStatus::Pending,
        resolution: None,
    })
    .unwrap();
    match &doc.read_commands().unwrap()[0].payload {
        SessionCommandPayload::Run { request, .. } => {
            assert_eq!(request.attachments, vec!["/tmp/a.png".to_string()]);
        }
        other => panic!("unexpected payload {other:?}"),
    }
}
