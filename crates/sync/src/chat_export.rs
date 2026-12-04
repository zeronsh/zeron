use crate::chat_client::MAX_PUSH_BYTES;

#[derive(Debug, PartialEq, Eq)]
pub enum CappedExport {
    Chunks(Vec<Vec<u8>>),
    NeedsCheckpoint { blob: Vec<u8> },
}

fn split_peer_span(
    doc: &loro::LoroDoc,
    peer: u64,
    start: i32,
    end: i32,
    out: &mut Vec<Vec<u8>>,
) -> Result<bool, String> {
    let bytes = doc
        .export(loro::ExportMode::updates_in_range(vec![loro::IdSpan::new(
            peer, start, end,
        )]))
        .map_err(|e| e.to_string())?;
    if bytes.len() <= MAX_PUSH_BYTES {
        out.push(bytes);
        return Ok(true);
    }
    if end - start <= 1 {
        return Ok(false);
    }
    let middle = start + (end - start) / 2;
    if !split_peer_span(doc, peer, start, middle, out)? {
        return Ok(false);
    }
    split_peer_span(doc, peer, middle, end, out)
}

fn split_causal_spans(
    doc: &loro::LoroDoc,
    spans: &[loro::IdSpan],
    out: &mut Vec<Vec<u8>>,
) -> Result<bool, String> {
    if spans.is_empty() {
        return Ok(true);
    }
    let bytes = doc
        .export(loro::ExportMode::updates_in_range(spans.to_vec()))
        .map_err(|e| e.to_string())?;
    if bytes.len() <= MAX_PUSH_BYTES {
        out.push(bytes);
        return Ok(true);
    }
    if spans.len() == 1 {
        let span = spans[0];
        return split_peer_span(doc, span.peer, span.counter.start, span.counter.end, out);
    }
    let middle = spans.len() / 2;
    if !split_causal_spans(doc, &spans[..middle], out)? {
        return Ok(false);
    }
    split_causal_spans(doc, &spans[middle..], out)
}

pub fn export_updates_capped(
    doc: &loro::LoroDoc,
    since: &loro::VersionVector,
) -> Result<CappedExport, String> {
    let vv = doc.oplog_vv();
    if since.includes_vv(&vv) {
        return Ok(CappedExport::Chunks(Vec::new()));
    }
    let whole = doc
        .export(loro::ExportMode::updates(since))
        .map_err(|e| e.to_string())?;
    if whole.len() <= MAX_PUSH_BYTES {
        return Ok(CappedExport::Chunks(vec![whole]));
    }
    let mut causal = Vec::new();
    let frontiers: Vec<loro::ID> = doc.oplog_frontiers().iter().collect();
    let travelled = doc.travel_change_ancestors(&frontiers, &mut |change| {
        let peer = change.id.peer;
        let floor = since.get(&peer).copied().unwrap_or(0);
        let change_start = change.id.counter;
        let change_end = change_start.saturating_add(change.len as i32);
        if change_end > floor {
            causal.push(loro::IdSpan::new(peer, change_start.max(floor), change_end));
        }
        std::ops::ControlFlow::Continue(())
    });
    if travelled.is_ok() && !causal.is_empty() {
        causal.reverse();
        let mut out = Vec::new();
        if split_causal_spans(doc, &causal, &mut out)? {
            return Ok(CappedExport::Chunks(out));
        }
        return Ok(CappedExport::NeedsCheckpoint { blob: whole });
    }
    let mut out = Vec::new();
    let mut peers: Vec<_> = vv.iter().collect();
    peers.sort_by_key(|(peer, _)| **peer);
    for (&peer, &end) in peers {
        let start = since.get(&peer).copied().unwrap_or(0);
        if end > start && !split_peer_span(doc, peer, start, end, &mut out)? {
            return Ok(CappedExport::NeedsCheckpoint { blob: whole });
        }
    }
    Ok(CappedExport::Chunks(out))
}

pub fn publication_updates(doc: &loro::LoroDoc) -> Result<CappedExport, String> {
    export_updates_capped(doc, &loro::VersionVector::default())
}

pub struct OwnOpsOrder {
    peer: loro::PeerID,
    next: loro::Counter,
}

impl OwnOpsOrder {
    pub fn new(doc: &loro::LoroDoc) -> Self {
        let peer = doc.peer_id();
        Self {
            peer,
            next: doc.oplog_vv().get(&peer).copied().unwrap_or(0),
        }
    }

    pub fn order(&mut self, doc: &loro::LoroDoc, bytes: &[u8]) -> CappedExport {
        let fallback = || {
            if bytes.len() > MAX_PUSH_BYTES {
                CappedExport::NeedsCheckpoint {
                    blob: bytes.to_vec(),
                }
            } else {
                CappedExport::Chunks(vec![bytes.to_vec()])
            }
        };
        let Ok(meta) = loro::LoroDoc::decode_import_blob_meta(bytes, false) else {
            return fallback();
        };
        let mut own = meta.partial_end_vv.iter();
        let (Some((&peer, &end)), None) = (own.next(), own.next()) else {
            return fallback();
        };
        let start = meta.partial_start_vv.get(&peer).copied().unwrap_or(0);
        if peer != self.peer {
            self.peer = peer;
            self.next = start;
        }
        if end <= self.next {
            return CappedExport::Chunks(Vec::new());
        }
        let from = self.next;
        self.next = end;
        if start != from || bytes.len() > MAX_PUSH_BYTES {
            let mut out = Vec::new();
            match split_peer_span(doc, peer, from, end, &mut out) {
                Ok(true) => CappedExport::Chunks(out),
                Ok(false) => {
                    let blob = doc
                        .export(loro::ExportMode::updates_in_range(vec![loro::IdSpan::new(
                            peer, from, end,
                        )]))
                        .unwrap_or_else(|_| bytes.to_vec());
                    CappedExport::NeedsCheckpoint { blob }
                }
                Err(err) => {
                    tracing::warn!(%err, "chat2: couldn't reorder or split a local update; routing as fallback");
                    fallback()
                }
            }
        } else {
            CappedExport::Chunks(vec![bytes.to_vec()])
        }
    }
}
