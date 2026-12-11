use serde::{Deserialize, Serialize};

pub mod frame_type {
    pub const HELLO: u8 = 0x01;
    pub const STATE: u8 = 0x02;
    pub const ROWS_REQ: u8 = 0x03;
    pub const ROW: u8 = 0x04;
    pub const ROWS_DONE: u8 = 0x05;
    pub const PUSH: u8 = 0x06;
    pub const ACK: u8 = 0x07;
    pub const PRESENCE: u8 = 0x08;
    pub const PROBE: u8 = 0x09;
    pub const PROBE_OK: u8 = 0x0a;
    pub const ERROR: u8 = 0x0b;
    pub const RELAY: u8 = 0x0c;
    pub const ANNOUNCE: u8 = 0x0d;
    pub const SYNC_REQ: u8 = 0x0e;
    pub const SYNC_DATA: u8 = 0x0f;
    pub const ENQUEUE: u8 = 0x10;
    pub const QUEUED: u8 = 0x11;
    pub const QUEUE_REQ: u8 = 0x12;
    pub const QUEUE_DONE: u8 = 0x13;
    pub const DELIVERED: u8 = 0x14;
    pub const LEGACY_PEER: u8 = 0x15;
    pub const COMMENT_POST: u8 = 0x16;
    pub const COMMENT_EVENT: u8 = 0x17;
    pub const COMMENTS_SYNC: u8 = 0x18;
}

pub fn is_relay_frame(kind: u8) -> bool {
    matches!(
        kind,
        frame_type::RELAY
            | frame_type::ANNOUNCE
            | frame_type::SYNC_REQ
            | frame_type::SYNC_DATA
            | frame_type::QUEUE_DONE
            | frame_type::LEGACY_PEER
    )
}

pub const MAX_HEADER_BYTES: usize = 4096;

#[derive(Debug, Clone, PartialEq)]
pub struct WireFrame {
    pub kind: u8,
    pub header: serde_json::Value,
    pub payload: Vec<u8>,
}

pub fn encode(kind: u8, header: &impl Serialize, payload: &[u8]) -> Vec<u8> {
    let header = serde_json::to_vec(header).expect("frame header serializes");
    let mut out = Vec::with_capacity(5 + header.len() + payload.len());
    out.push(kind);
    out.extend_from_slice(&(header.len() as u32).to_le_bytes());
    out.extend_from_slice(&header);
    out.extend_from_slice(payload);
    out
}

pub fn decode(bytes: &[u8]) -> Option<WireFrame> {
    if bytes.len() < 5 {
        return None;
    }
    let kind = bytes[0];
    let header_len = u32::from_le_bytes(bytes[1..5].try_into().ok()?) as usize;
    if header_len > MAX_HEADER_BYTES || 5 + header_len > bytes.len() {
        return None;
    }
    let header: serde_json::Value = serde_json::from_slice(&bytes[5..5 + header_len]).ok()?;
    if !header.is_object() {
        return None;
    }
    Some(WireFrame {
        kind,
        header,
        payload: bytes[5 + header_len..].to_vec(),
    })
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HelloHeader<'a> {
    pub cursor: u64,
    pub device: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub relay: Option<u8>,
    #[serde(rename = "gen", skip_serializing_if = "Option::is_none")]
    pub room_gen: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub relaying: Option<u8>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RowsReqHeader {
    pub after: u64,
    pub exclude_own: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PushHeader<'a> {
    pub batch_id: &'a str,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PresenceOutHeader {
    pub at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StateHeader {
    pub head_seq: u64,
    pub seq_floor: u64,
    pub checkpoint_seq: u64,
    pub checkpoint_size: u64,
    #[serde(default)]
    pub row_count: u64,
    #[serde(default)]
    pub row_bytes: u64,
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub frozen: Option<bool>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RowHeader {
    pub seq: u64,
    pub device: String,
    pub batch_id: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RowsDoneHeader {
    pub head_seq: u64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AckHeader {
    pub batch_id: String,
    pub seq: u64,
    #[serde(default)]
    pub dup: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PresenceInHeader {
    pub device: String,
    pub at: i64,
    #[serde(default)]
    pub user_id: Option<String>,
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub role: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CommentPostHeader {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub op: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CommentPostPayload {
    pub body: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_to_message_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mentions: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CommentEventHeader {
    pub op: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seq: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommentEventPayload {
    #[serde(default)]
    pub op: String,
    pub comment: zeron_proto::SessionComment,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommentsSyncReqHeader {
    pub after_seq: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CommentsSyncHeader {
    pub head_seq: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after_seq: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub count: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CommentsSyncPayload {
    #[serde(default)]
    pub comments: Vec<zeron_proto::SessionComment>,
    #[serde(default)]
    pub head_seq: u64,
}

pub fn parse_comment_event(frame: &WireFrame) -> Option<CommentEventPayload> {
    let header_op = frame
        .header
        .get("op")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    if !frame.payload.is_empty() {
        if let Ok(mut parsed) = serde_json::from_slice::<CommentEventPayload>(&frame.payload) {
            if parsed.op.is_empty() {
                parsed.op = header_op;
            }
            return Some(parsed);
        }
        if let Ok(comment) = serde_json::from_slice::<zeron_proto::SessionComment>(&frame.payload)
        {
            return Some(CommentEventPayload {
                op: header_op,
                comment,
            });
        }
    }
    if frame.header.get("comment").is_some()
        && let Ok(mut parsed) = serde_json::from_value::<CommentEventPayload>(frame.header.clone())
    {
        if parsed.op.is_empty() {
            parsed.op = header_op;
        }
        return Some(parsed);
    }
    None
}

pub fn parse_comments_sync(frame: &WireFrame) -> Option<CommentsSyncPayload> {
    let header = serde_json::from_value::<CommentsSyncHeader>(frame.header.clone()).ok();
    let header_head_seq = header.as_ref().map(|h| h.head_seq).unwrap_or(0);
    if !frame.payload.is_empty() {
        if let Ok(mut parsed) = serde_json::from_slice::<CommentsSyncPayload>(&frame.payload) {
            if parsed.head_seq == 0 {
                parsed.head_seq = header_head_seq;
            }
            return Some(parsed);
        }
        if let Ok(comments) =
            serde_json::from_slice::<Vec<zeron_proto::SessionComment>>(&frame.payload)
        {
            return Some(CommentsSyncPayload {
                comments,
                head_seq: header_head_seq,
            });
        }
    }
    if frame.header.get("comments").is_some()
        && let Ok(mut parsed) = serde_json::from_value::<CommentsSyncPayload>(frame.header.clone())
    {
        if parsed.head_seq == 0 {
            parsed.head_seq = header_head_seq;
        }
        return Some(parsed);
    }
    header.map(|h| CommentsSyncPayload {
        comments: Vec::new(),
        head_seq: h.head_seq,
    })
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProbeOkHeader {
    pub head_seq: u64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ErrorHeader {
    pub code: String,
    #[serde(default)]
    pub message: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pins_the_wire_layout() {
        let frame = encode(
            frame_type::PUSH,
            &serde_json::json!({"batchId": "b1"}),
            &[9, 8, 7],
        );
        assert_eq!(frame[0], frame_type::PUSH);
        let header = br#"{"batchId":"b1"}"#;
        assert_eq!(&frame[1..5], &(header.len() as u32).to_le_bytes());
        assert_eq!(&frame[5..5 + header.len()], header);
        assert_eq!(&frame[5 + header.len()..], &[9, 8, 7]);
    }

    #[test]
    fn round_trips_and_rejects_malformed() {
        let payload = vec![1u8; 1000];
        let frame = encode(frame_type::ROW, &serde_json::json!({"seq": 7}), &payload);
        let decoded = decode(&frame).unwrap();
        assert_eq!(decoded.kind, frame_type::ROW);
        assert_eq!(decoded.header["seq"], 7);
        assert_eq!(decoded.payload, payload);

        assert!(decode(&[]).is_none());
        assert!(decode(&[frame_type::HELLO]).is_none());
        let mut truncated = encode(frame_type::HELLO, &serde_json::json!({}), &[]);
        truncated[1..5].copy_from_slice(&9999u32.to_le_bytes());
        assert!(decode(&truncated).is_none());
        let arr = encode(frame_type::HELLO, &serde_json::json!([1]), &[]);
        assert!(decode(&arr).is_none());
        let fat = encode(
            frame_type::HELLO,
            &serde_json::json!({"pad": "x".repeat(MAX_HEADER_BYTES)}),
            &[],
        );
        assert!(decode(&fat).is_none());
    }

    #[test]
    fn typed_headers_parse_server_shapes() {
        let state: StateHeader = serde_json::from_value(serde_json::json!({
            "headSeq": 10, "seqFloor": 3, "checkpointSeq": 3,
            "checkpointSize": 160_000, "rowCount": 7, "rowBytes": 14_000
        }))
        .unwrap();
        assert_eq!(state.head_seq, 10);
        assert_eq!(state.checkpoint_seq, 3);
        assert_eq!(state.role, None);
        assert_eq!(state.frozen, None);

        let viewer_state: StateHeader = serde_json::from_value(serde_json::json!({
            "headSeq": 10, "seqFloor": 3, "checkpointSeq": 3,
            "checkpointSize": 160_000, "role": "viewer", "frozen": true
        }))
        .unwrap();
        assert_eq!(viewer_state.role.as_deref(), Some("viewer"));
        assert_eq!(viewer_state.frozen, Some(true));

        let ack: AckHeader =
            serde_json::from_value(serde_json::json!({"batchId": "b", "seq": 4})).unwrap();
        assert!(!ack.dup);

        let presence_legacy: PresenceInHeader =
            serde_json::from_value(serde_json::json!({"device": "d1", "at": 100})).unwrap();
        assert_eq!(presence_legacy.user_id, None);
        assert_eq!(presence_legacy.state, None);
        assert_eq!(presence_legacy.role, None);

        let presence_v2: PresenceInHeader = serde_json::from_value(serde_json::json!({
            "device": "d1", "at": 100, "userId": "u1", "state": "typing", "role": "driver"
        }))
        .unwrap();
        assert_eq!(presence_v2.user_id.as_deref(), Some("u1"));
        assert_eq!(presence_v2.state.as_deref(), Some("typing"));
        assert_eq!(presence_v2.role.as_deref(), Some("driver"));
    }

    #[test]
    fn comment_frames_parse_header_and_payload() {
        let comment = zeron_proto::SessionComment {
            seq: 4,
            id: "c-4".into(),
            chat_id: "chat-1".into(),
            author_user_id: "u1".into(),
            body: "hi @u2".into(),
            reply_to_message_id: None,
            mentions: vec!["u2".into()],
            created_at: 1000,
            edited_at: None,
            deleted_at: None,
        };
        let event_payload = serde_json::to_vec(&serde_json::json!({
            "op": "add",
            "comment": comment,
        }))
        .unwrap();
        let event_frame = decode(&encode(
            frame_type::COMMENT_EVENT,
            &CommentEventHeader {
                op: "add".into(),
                seq: Some(4),
                id: Some("c-4".into()),
                client_id: Some("cid-1".into()),
            },
            &event_payload,
        ))
        .unwrap();
        let parsed_event = parse_comment_event(&event_frame).unwrap();
        assert_eq!(parsed_event.op, "add");
        assert_eq!(parsed_event.comment, comment);

        let sync_payload = serde_json::to_vec(&CommentsSyncPayload {
            comments: vec![comment.clone()],
            head_seq: 4,
        })
        .unwrap();
        let sync_frame = decode(&encode(
            frame_type::COMMENTS_SYNC,
            &CommentsSyncHeader {
                head_seq: 4,
                after_seq: Some(0),
                count: Some(1),
            },
            &sync_payload,
        ))
        .unwrap();
        let parsed_sync = parse_comments_sync(&sync_frame).unwrap();
        assert_eq!(parsed_sync.head_seq, 4);
        assert_eq!(parsed_sync.comments, vec![comment]);
    }
}
