use base64::Engine as _;

use crate::http_error::describe_http_error;

pub(crate) const CHAT2_CHECKPOINT_SINGLE_MAX: usize = 32 * 1024 * 1024;
pub(crate) const CHAT2_CHECKPOINT_PART_BYTES: usize = 8 * 1024 * 1024;

pub(crate) fn chat2_checkpoint_parts(len: usize) -> usize {
    if len <= CHAT2_CHECKPOINT_SINGLE_MAX { 1 } else { len.div_ceil(CHAT2_CHECKPOINT_PART_BYTES) }
}

#[derive(Debug, PartialEq)]
pub(crate) enum CheckpointPost {
    Rejected(u16, String),
    Failed(String),
}

fn acked_upload_id(body: &str, expected: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|v| v.get("upload").and_then(|u| u.as_str()).map(|s| s == expected))
        .unwrap_or(false)
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn post_chat2_checkpoint(
    http: &reqwest::Client,
    edge_url: &str,
    chat_id: &str,
    bearer: &str,
    seq_covered: u64,
    frontier: &[u8],
    commit_flags: &str,
    snapshot: Vec<u8>,
) -> Result<(), CheckpointPost> {
    let base = format!("{}/chat2/{}", edge_url.trim_end_matches('/'), chat_id);
    let frontier = base64::engine::general_purpose::STANDARD.encode(frontier);
    let send = |request: reqwest::RequestBuilder| async move {
        match request.timeout(std::time::Duration::from_secs(300)).bearer_auth(bearer).send().await {
            Ok(res) if res.status().is_success() => Ok(res.text().await.unwrap_or_default()),
            Ok(res) => {
                let status = res.status().as_u16();
                Err(CheckpointPost::Rejected(status, res.text().await.unwrap_or_default()))
            }
            Err(err) => Err(CheckpointPost::Failed(describe_http_error(err))),
        }
    };
    let len = snapshot.len();
    if chat2_checkpoint_parts(len) == 1 {
        let url = format!("{base}/checkpoint?seqCovered={seq_covered}{commit_flags}");
        send(http.post(url).header("x-chat2-frontier", frontier).body(snapshot)).await?;
        return Ok(());
    }
    let upload = uuid::Uuid::new_v4().to_string();
    let probe_body = send(http.get(format!("{base}/checkpoint-part?upload={upload}"))).await?;
    if !acked_upload_id(&probe_body, &upload) {
        return Err(CheckpointPost::Failed(
            "edge did not acknowledge multipart upload id".into(),
        ));
    }
    let snapshot = bytes::Bytes::from(snapshot);
    for offset in (0..len).step_by(CHAT2_CHECKPOINT_PART_BYTES) {
        let part = snapshot.slice(offset..(offset + CHAT2_CHECKPOINT_PART_BYTES).min(len));
        let body = send(
            http.post(format!("{base}/checkpoint-part?offset={offset}&upload={upload}"))
                .body(part),
        )
        .await?;
        if !acked_upload_id(&body, &upload) {
            return Err(CheckpointPost::Failed(
                "edge did not acknowledge multipart upload id".into(),
            ));
        }
    }
    let url = format!(
        "{base}/checkpoint?seqCovered={seq_covered}&staged={len}&upload={upload}{commit_flags}"
    );
    send(http.post(url).header("x-chat2-frontier", frontier)).await?;
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HealClaim {
    Healed,
    NotCovered,
    Unsupported,
    Failed,
}

pub(crate) async fn post_heal_claim(
    http: &reqwest::Client,
    edge_url: &str,
    chat_id: &str,
    bearer: &str,
    version: &[u8],
) -> HealClaim {
    let url = format!("{}/chat2/{}/heal", edge_url.trim_end_matches('/'), chat_id);
    let version = base64::engine::general_purpose::STANDARD.encode(version);
    let request = http
        .post(url)
        .header("x-chat2-version", version)
        .timeout(std::time::Duration::from_secs(30))
        .bearer_auth(bearer);
    match request.send().await {
        Ok(res) if res.status().is_success() => HealClaim::Healed,
        Ok(res) if res.status().as_u16() == 409 => HealClaim::NotCovered,
        Ok(res) if matches!(res.status().as_u16(), 404 | 405) => HealClaim::Unsupported,
        Ok(_) | Err(_) => HealClaim::Failed,
    }
}

pub(crate) async fn fetch_chat2_checkpoint_frontier(
    http: &reqwest::Client,
    edge_url: &str,
    chat_id: &str,
    bearer: &str,
    after: u64,
) -> Option<Vec<u8>> {
    let url = format!(
        "{}/chat2/{}/rows?after={after}&relay=1",
        edge_url.trim_end_matches('/'),
        chat_id
    );
    let res = http
        .get(url)
        .timeout(std::time::Duration::from_secs(15))
        .bearer_auth(bearer)
        .send()
        .await
        .ok()?;
    if !res.status().is_success() {
        return None;
    }
    let body = res.bytes().await.ok()?;
    if body.len() < 4 {
        return None;
    }
    let len = u32::from_le_bytes([body[0], body[1], body[2], body[3]]) as usize;
    if 4 + len > body.len() {
        return None;
    }
    let frame = zeron_sync::chat_frames::decode(&body[4..4 + len])?;
    if frame.kind != zeron_sync::chat_frames::frame_type::STATE || frame.payload.is_empty() {
        return None;
    }
    Some(frame.payload)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
        m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    type Heard = Arc<Mutex<Vec<(String, Vec<u8>)>>>;

    #[derive(Clone, Copy)]
    enum EdgeMode {
        Current,
        NoParts,
        LegacySharedSlot,
    }

    async fn fake_edge(mode: EdgeMode) -> (String, Heard) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let heard: Heard = Arc::default();
        let log = heard.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else { return };
                let log = log.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    loop {
                        let head_end = loop {
                            if let Some(at) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                                break at + 4;
                            }
                            let mut chunk = vec![0; 1 << 20];
                            match socket.read(&mut chunk).await {
                                Ok(0) | Err(_) => return,
                                Ok(n) => buf.extend_from_slice(&chunk[..n]),
                            }
                        };
                        let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
                        let mut first_line = head.split_whitespace();
                        let method = first_line.next().unwrap_or_default().to_owned();
                        let target = first_line.next().unwrap_or_default().to_owned();
                        let len: usize = head
                            .lines()
                            .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse().unwrap_or(0)))
                            .unwrap_or(0);
                        while buf.len() < head_end + len {
                            let mut chunk = vec![0; 1 << 20];
                            match socket.read(&mut chunk).await {
                                Ok(0) | Err(_) => return,
                                Ok(n) => buf.extend_from_slice(&chunk[..n]),
                            }
                        }
                        let body = buf[head_end..head_end + len].to_vec();
                        buf.drain(..head_end + len);
                        let is_part = target.contains("/checkpoint-part");
                        let refuse = (matches!(mode, EdgeMode::NoParts) && is_part)
                            || (matches!(mode, EdgeMode::LegacySharedSlot) && method == "GET" && is_part);
                        let upload_param = target
                            .split("upload=")
                            .nth(1)
                            .map(|v| v.split('&').next().unwrap_or(v));
                        let reply_body = if !refuse
                            && is_part
                            && matches!(mode, EdgeMode::Current)
                            && let Some(upload) = upload_param
                        {
                            format!(r#"{{"ok":true,"staged":{},"upload":"{upload}"}}"#, body.len())
                        } else if !refuse && is_part {
                            format!(r#"{{"ok":true,"staged":{}}}"#, body.len())
                        } else {
                            "{}".to_owned()
                        };
                        lock(&log).push((format!("{method} {target}"), body));
                        let status = if refuse { "404 Not Found" } else { "200 OK" };
                        let _ = socket
                            .write_all(
                                format!(
                                    "HTTP/1.1 {status}\r\ncontent-length: {}\r\n\r\n{reply_body}",
                                    reply_body.len()
                                )
                                .as_bytes(),
                            )
                            .await;
                    }
                });
            }
        });
        (url, heard)
    }

    fn whale() -> (loro::LoroDoc, Vec<u8>) {
        let doc = loro::LoroDoc::new();
        let turns = doc.get_list("turns");
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut written = 0usize;
        while written < CHAT2_CHECKPOINT_SINGLE_MAX + 4 * 1024 * 1024 {
            let turn: String = (0..256 * 1024)
                .map(|_| {
                    seed ^= seed << 13;
                    seed ^= seed >> 7;
                    seed ^= seed << 17;
                    char::from(b'!' + (seed % 90) as u8)
                })
                .collect();
            written += turn.len();
            turns.push(turn.as_str()).unwrap();
            doc.commit();
        }
        let snapshot = doc.export(loro::ExportMode::Snapshot).unwrap();
        (doc, snapshot)
    }

    #[tokio::test]
    async fn a_checkpoint_past_one_request_goes_in_parts_and_lands_whole() {
        let (doc, snapshot) = whale();
        assert!(snapshot.len() > CHAT2_CHECKPOINT_SINGLE_MAX);
        let (url, heard) = fake_edge(EdgeMode::Current).await;
        let http = reqwest::Client::new();
        let posted = post_chat2_checkpoint(&http, &url, "chat-1", "bearer", 42, b"\x01", "&atFloor=1", snapshot.clone()).await;
        assert_eq!(posted, Ok(()));
        let heard = lock(&heard).clone();
        let parts = chat2_checkpoint_parts(snapshot.len());
        assert_eq!(heard.len(), parts + 2, "preflight probe, its parts, then the commit");
        let upload = heard[0]
            .0
            .split("upload=")
            .nth(1)
            .expect("upload query parameter")
            .to_owned();
        assert!(!upload.is_empty());
        assert_eq!(heard[0].0, format!("GET /chat2/chat-1/checkpoint-part?upload={upload}"));
        assert!(heard[0].1.is_empty());
        let mut whole = Vec::new();
        for (i, (target, body)) in heard[1..1 + parts].iter().enumerate() {
            assert_eq!(
                target,
                &format!(
                    "POST /chat2/chat-1/checkpoint-part?offset={}&upload={upload}",
                    i * CHAT2_CHECKPOINT_PART_BYTES
                )
            );
            assert!(body.len() <= CHAT2_CHECKPOINT_PART_BYTES);
            whole.extend_from_slice(body);
        }
        assert_eq!(
            heard[parts + 1].0,
            format!(
                "POST /chat2/chat-1/checkpoint?seqCovered=42&staged={}&upload={upload}&atFloor=1",
                snapshot.len()
            )
        );
        assert!(heard[parts + 1].1.is_empty());
        assert!(whole == snapshot, "the parts make the snapshot");
        let reader = loro::LoroDoc::new();
        reader.import(&whole).unwrap();
        assert_eq!(reader.get_deep_value(), doc.get_deep_value());
    }

    #[tokio::test]
    async fn a_small_one_is_one_request_and_an_old_edge_refuses_parts() {
        let (url, heard) = fake_edge(EdgeMode::NoParts).await;
        let http = reqwest::Client::new();
        let small = vec![7u8; 1024];
        assert_eq!(post_chat2_checkpoint(&http, &url, "c", "b", 3, b"\x01", "", small.clone()).await, Ok(()));
        assert_eq!(lock(&heard).clone(), vec![("POST /chat2/c/checkpoint?seqCovered=3".to_owned(), small)]);
        lock(&heard).clear();
        let large = vec![9u8; CHAT2_CHECKPOINT_SINGLE_MAX + 1];
        assert_eq!(
            post_chat2_checkpoint(&http, &url, "c", "b", 3, b"\x01", "", large).await,
            Err(CheckpointPost::Rejected(404, "{}".to_owned()))
        );
        let heard = lock(&heard).clone();
        assert_eq!(heard.len(), 1, "stops at the non-mutating preflight");
        assert!(heard[0].0.starts_with("GET /chat2/c/checkpoint-part?upload="));
        assert!(heard[0].1.is_empty());
    }

    #[tokio::test]
    async fn an_edge_ignoring_upload_id_aborts_before_writing_part_zero() {
        let (url, heard) = fake_edge(EdgeMode::LegacySharedSlot).await;
        let http = reqwest::Client::new();
        let large = vec![5u8; CHAT2_CHECKPOINT_SINGLE_MAX + 1];
        let result = post_chat2_checkpoint(&http, &url, "c", "b", 3, b"\x01", "", large).await;
        assert!(matches!(result, Err(CheckpointPost::Rejected(404, _))));
        let heard = lock(&heard).clone();
        assert_eq!(heard.len(), 1, "must abort on preflight without sending any POST bytes");
        assert!(heard[0].0.starts_with("GET /chat2/c/checkpoint-part?upload="));
        assert!(heard[0].1.is_empty());
    }

    #[tokio::test]
    async fn fetch_checkpoint_frontier_decodes_little_endian_rows_framing() {
        let frontier = vec![1u8, 1, 20, 2, 6];
        let state_frame = zeron_sync::chat_frames::encode(
            zeron_sync::chat_frames::frame_type::STATE,
            &serde_json::json!({
                "headSeq": 0, "seqFloor": 0, "checkpointSeq": 0,
                "checkpointSize": 64, "rowCount": 0, "rowBytes": 0
            }),
            &frontier,
        );
        let serve = |big_endian: bool| {
            let frame = state_frame.clone();
            async move {
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                let url = format!("http://{}", listener.local_addr().unwrap());
                tokio::spawn(async move {
                    let Ok((mut socket, _)) = listener.accept().await else { return };
                    let mut req = [0u8; 4096];
                    let _ = socket.read(&mut req).await;
                    let mut payload = Vec::with_capacity(4 + frame.len());
                    let prefix = if big_endian {
                        (frame.len() as u32).to_be_bytes()
                    } else {
                        (frame.len() as u32).to_le_bytes()
                    };
                    payload.extend_from_slice(&prefix);
                    payload.extend_from_slice(&frame);
                    let head = format!(
                        "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                        payload.len()
                    );
                    let _ = socket.write_all(head.as_bytes()).await;
                    let _ = socket.write_all(&payload).await;
                });
                url
            }
        };

        let http = reqwest::Client::new();
        let le_url = serve(false).await;
        assert_eq!(
            fetch_chat2_checkpoint_frontier(&http, &le_url, "chat-le", "bearer", 0).await,
            Some(frontier)
        );
        let be_url = serve(true).await;
        assert_eq!(
            fetch_chat2_checkpoint_frontier(&http, &be_url, "chat-be", "bearer", 0).await,
            None
        );
    }
}
