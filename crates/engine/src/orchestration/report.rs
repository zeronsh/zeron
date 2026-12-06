//! `Orchestrate{op: report}`: a crew thread reports to its orchestrator.
//!
//! Here, on the crew thread's engine: the crew row's last report, the item's
//! progress and links, and a comms event. The orchestrator is always the
//! crew row's, never what the caller says. The report then goes to the
//! orchestrator's host as a `crewReport` command in its doc, which files it
//! in the transcript as "Crew updates" and wakes it when it should
//! (`doc_host/crew_inbox.rs`).

use chrono::Utc;
use serde_json::{Value, json};
use zeron_proto::orchestration::{CommKind, Report, ReportHead, ReportState, WorkLink};
use zeron_rpc::RpcError;

use crate::rpc::EngineRpc;
use zeron_doc::SessionCommandPayload;

/// The `report` op's fields (`OrchestrateOp::Report`).
#[derive(Debug, Clone, PartialEq)]
pub struct ReportParams {
    pub state: ReportState,
    pub summary: String,
    pub detail: String,
    pub item_id: Option<String>,
    pub links: Vec<WorkLink>,
    pub progress: Option<f32>,
    /// A flow step's outcome.
    pub result: Option<zeron_proto::orchestration::flow::FlowResult>,
}

/// A crew thread's message to its orchestrator, as a `message` report: the
/// first line its summary, the whole text its detail.
pub(crate) fn message_report(text: &str) -> ReportParams {
    let text = text.trim();
    let summary = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("Message").to_owned();
    ReportParams {
        state: ReportState::Message,
        summary,
        detail: text.to_owned(),
        item_id: None,
        links: Vec::new(),
        progress: None,
        result: None,
    }
}

/// A summary is one line of at most this many characters.
pub const MAX_SUMMARY_CHARS: usize = 140;

/// File `params` as `caller_chat`'s report. Replies `{id}` (the report's).
pub async fn file_report(
    ctx: &EngineRpc,
    caller_chat: &str,
    params: ReportParams,
) -> Result<Value, RpcError> {
    let Some(member) = ctx.orchestration().crew_of(caller_chat) else {
        return Err(RpcError::Failed(
            "Only a crew thread reports: this chat isn't in an orchestrator's crew".into(),
        ));
    };
    file_report_for(ctx, caller_chat, &member, params).await
}

/// Commit a report's crew head and board-item updates inside one registry
/// transaction, verifying that `caller_chat` is still an active member of
/// `expected_orchestrator` with the exact `expected_joined_at` timestamp.
pub(crate) fn commit_report(
    orchestration: &super::Orchestration,
    caller_chat: &str,
    expected_orchestrator: &str,
    expected_joined_at: chrono::DateTime<Utc>,
    summary: String,
    params: ReportParams,
) -> Result<Report, RpcError> {
    orchestration.workspace().write_orchestration(|doc| {
        let Some(mut current) = doc.crew_member(caller_chat).filter(|m| !m.released) else {
            return Err(RpcError::Failed(
                "Your crew membership changed while filing this report; please retry".into(),
            ));
        };
        if current.orchestrator_id != expected_orchestrator || current.joined_at != expected_joined_at {
            return Err(RpcError::Failed(
                "Your crew membership changed while filing this report; please retry".into(),
            ));
        }
        // An item it names counts only when it's on its own orchestrator's
        // board; otherwise its own item (also checked against the current board).
        let named = params.item_id.clone().filter(|id| {
            doc.work_item(id).is_some_and(|item| {
                !item.removed
                    && item.orchestrator_id.as_deref() == Some(current.orchestrator_id.as_str())
            })
        });
        let item_id = named.or_else(|| {
            current.item_id.clone().filter(|id| {
                doc.work_item(id).is_some_and(|item| {
                    !item.removed
                        && item.orchestrator_id.as_deref() == Some(current.orchestrator_id.as_str())
                })
            })
        });
        let now = Utc::now();
        let report = Report {
            id: uuid::Uuid::new_v4().simple().to_string(),
            orchestrator_id: current.orchestrator_id.clone(),
            from_chat: caller_chat.to_owned(),
            item_id,
            state: params.state,
            summary,
            detail: params.detail,
            links: params.links,
            progress: params.progress.filter(|p| p.is_finite()).map(|p| p.clamp(0.0, 1.0)),
            at: now,
            result: params.result,
        };
        current.last_report = Some(ReportHead {
            id: report.id.clone(),
            state: report.state,
            summary: report.summary.clone(),
            at: report.at,
        });
        doc.upsert_crew_member(&current);
        if let Some(item_id) = report.item_id.as_deref()
            && let Some(mut item) = doc.work_item(item_id).filter(|i| !i.removed)
        {
            if let Some(progress) = report.progress {
                item.progress = Some(progress);
            }
            super::merge_links(&mut item.links, report.links.clone());
            let joins = !item.threads.iter().any(|t| t == caller_chat);
            if joins {
                item.threads.push(caller_chat.to_owned());
                item.threads_at = Some(now);
            }
            item.updated_at = now;
            doc.upsert_work_item(&item);
            // On it by its own report: the card's guest, whose word isn't
            // the card's.
            if joins {
                super::board::joined_by_report(doc, item_id, caller_chat, now);
            }
        }
        Ok(report)
    })
}

/// File `params` as `caller_chat`'s report bound to `expected`'s membership
/// (`orchestrator_id` and `joined_at`). Replies `{id}` (the report's).
pub(crate) async fn file_report_for(
    ctx: &EngineRpc,
    caller_chat: &str,
    expected: &zeron_proto::orchestration::CrewMember,
    params: ReportParams,
) -> Result<Value, RpcError> {
    let orchestration = ctx.orchestration();
    let summary = super::excerpt(&params.summary, MAX_SUMMARY_CHARS);
    if summary.is_empty() {
        return Err(RpcError::BadParams("A report needs a summary".into()));
    }
    let report = commit_report(
        orchestration,
        caller_chat,
        &expected.orchestrator_id,
        expected.joined_at,
        summary,
        params,
    )?;
    // A report is a step of the thread's own work (its host is this engine:
    // its agent's Zeron server dials it).
    orchestration
        .progress()
        .on_report(orchestration, caller_chat, report.state, report.at);
    orchestration.comms().say_for_membership(
        CommKind::Report,
        caller_chat,
        &report.orchestrator_id,
        &report.summary,
        &expected.orchestrator_id,
        expected.joined_at,
    );
    // A flow step's report leads its run on: the engine's own doing, for the
    // person who started the run (not the reporting thread, which can't
    // start threads).
    zeron_rpc::with_caller(zeron_rpc::Caller::Local, async { ctx.flow_on_report(&report) }).await;
    let id = report.id.clone();
    let orchestrator = report.orchestrator_id.clone();
    if let Err(err) = ctx
        .doc_host_ref()
        .queue_command(&orchestrator, SessionCommandPayload::CrewReport { report })
    {
        tracing::warn!(orchestrator = %orchestrator, error = %err, "report: couldn't reach the orchestrator's transcript");
    }
    Ok(json!({ "id": id }))
}
