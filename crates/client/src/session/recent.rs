use std::sync::{Arc, Weak};

use tokio_util::sync::CancellationToken;
use zeron_doc::{
    SessionMessageEntry, TranscriptBaseline, TranscriptUpdate, TranscriptWindow,
    apply_transcript_frame,
};
use zeron_rpc::methods;

use super::SessionCore;
use super::snapshot::Entry;
use super::transcript::{Tracker, append_hint};
use crate::client::ClientInner;

const RECENT_ENTRIES: usize = 4;

pub(super) struct Recent {
    pub entries: Vec<Arc<Entry>>,
    pub live: bool,
}

impl Recent {
    pub fn build(rows: &[SessionMessageEntry], previous: Option<&Recent>, tracker: &mut Tracker) -> Self {
        let shown = previous.map_or(&[][..], |recent| &recent.entries);
        let slid_out = rows
            .first()
            .and_then(|first| shown.iter().position(|e| e.id == first.id))
            .unwrap_or(0);
        let mut entries = shown[..slid_out].to_vec();
        entries.extend(rows.iter().map(|row| match shown.iter().find(|e| e.id == row.id) {
            Some(old) if *old.message == *row => old.clone(),
            old => Arc::new(Entry {
                id: row.id.clone(),
                rev: tracker.next_rev(),
                append: old.and_then(|old| append_hint(old, row)),
                message: Arc::new(row.clone()),
                echo: None,
            }),
        }));
        Self { entries, live: true }
    }

    pub fn contains_id(&self, id: &str) -> bool {
        self.entries.iter().any(|e| e.id == id)
    }

    pub fn reached_by(&self, tracker: &Tracker) -> bool {
        self.entries.last().is_some_and(|newest| tracker.contains_id(&newest.id))
    }

    pub fn superseded_by(&self, tracker: &Tracker) -> bool {
        let stored = tracker.entries();
        let Some(newest) = self.entries.last() else {
            return true;
        };
        match stored.iter().rev().find(|e| e.id == newest.id) {
            Some(entry) => {
                !entry.is_streaming()
                    || TranscriptBaseline::capture(std::slice::from_ref(&entry.message))
                        .covers(&newest.message)
            }
            None => !self.live && !stored.is_empty(),
        }
    }
}

pub(super) async fn follow(
    core: Weak<SessionCore>,
    client: Weak<ClientInner>,
    device_id: String,
    chat_id: String,
    cancel: CancellationToken,
) {
    let watch = async {
        let subscribed = client
            .upgrade()?
            .host_subscribe(
                &device_id,
                methods::WATCH_DOC_MESSAGES,
                serde_json::json!({
                    "chatId": chat_id,
                    "window": TranscriptWindow::tail(RECENT_ENTRIES),
                }),
            )
            .await;
        let mut stream = match subscribed {
            Ok(stream) => stream,
            Err(err) => {
                tracing::debug!(chat = %chat_id, error = %err, "recent messages unavailable");
                return None;
            }
        };
        let mut rows = Vec::new();
        while let Some(item) = stream.recv().await {
            item.get("window")?;
            let update = serde_json::from_value::<TranscriptUpdate>(item).ok()?;
            apply_transcript_frame(&mut rows, update.frame).ok()?;
            if !core.upgrade()?.show_recent(&rows, &cancel) {
                break;
            }
        }
        Some(())
    };
    tokio::select! {
        _ = cancel.cancelled() => {}
        _ = watch => {}
    }
    if let Some(core) = core.upgrade() {
        core.settle_recent(&cancel);
    }
}
