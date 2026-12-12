//! Online speech recognition: the recording goes to a provider (ElevenLabs
//! Scribe) with the person's own API key, which stays in the model's folder
//! on this device, readable by them alone.
use anyhow::{Context, Result, bail};
use futures::{SinkExt, StreamExt};
use std::{
    fs::OpenOptions,
    io::Write,
    path::Path,
    sync::atomic::Ordering,
    time::{Duration, Instant},
};
use tokio_tungstenite::tungstenite::{
    Message as WsMessage,
    client::IntoClientRequest,
    http::HeaderValue,
};

use crate::{
    Cancel, Event, Job, Manifest, ONLINE_MAX_WORDS, ONLINE_SAFETY_SECONDS, StreamingRecording,
    WARM_UP, cancelled_token, resample,
};

const REALTIME_ENDPOINT: &str = "wss://api.elevenlabs.io/v1/speech-to-text/realtime";
const REALTIME_MODEL: &str = "scribe_v2_realtime";
const CHUNK_INTERVAL: Duration = Duration::from_millis(100);
const FINAL_COMMIT_WAIT: Duration = Duration::from_millis(2_500);

/// The file in the model's folder that holds the key.
pub const KEY_FILE: &str = "api-key";

/// Keeps `key` for the model in `dir`.
pub fn save_key(dir: &Path, key: &str) -> Result<()> {
    let key = key.trim();
    if key.is_empty() || key.len() > 512 || !key.bytes().all(|byte| byte.is_ascii_graphic()) {
        bail!("That doesn't look like an API key")
    }
    std::fs::create_dir_all(dir)?;
    let staging = dir.join(format!("{KEY_FILE}.{:016x}.part", rand_u64()));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&staging)?;
    let written = file
        .write_all(key.as_bytes())
        .and_then(|()| file.sync_all());
    drop(file);
    let result = written.and_then(|()| std::fs::rename(&staging, dir.join(KEY_FILE)));
    if result.is_err() {
        let _ = std::fs::remove_file(staging);
    }
    result?;
    Ok(())
}
pub(crate) fn key(dir: &Path) -> Option<String> {
    let key = std::fs::read_to_string(dir.join(KEY_FILE)).ok()?;
    let key = key.trim();
    (!key.is_empty()).then(|| key.to_owned())
}

pub struct Cloud {
    provider: String,
    key: String,
    language: Option<String>,
}
impl Cloud {
    pub(crate) fn load(dir: &Path, m: &Manifest) -> Result<Self> {
        let Some(provider) = m.cloud.clone() else {
            bail!("{} isn't an online model", m.name)
        };
        let Some(key) = key(dir) else {
            bail!("Add your {} API key in Settings → Voice.", m.name)
        };
        let language = match m.languages.as_slice() {
            [one] => Some(one.clone()),
            _ => None,
        };
        Ok(Self {
            provider,
            key,
            language,
        })
    }
    pub(crate) fn transcribe(
        &mut self,
        samples: Vec<f32>,
        rate: u32,
        cancel: &Cancel,
    ) -> Result<String> {
        let samples = resample::for_model(samples, rate)?;
        let wav = wav_16k(&samples);
        match self.provider.as_str() {
            "elevenlabs" => self.elevenlabs(wav, cancel),
            other => bail!("Unknown speech provider: {other}"),
        }
    }
    pub(crate) fn realtime<C: StreamingRecording>(
        &self,
        job: &Job,
        start: impl FnOnce() -> Result<C>,
        on_limit: impl FnOnce(),
    ) -> Result<Option<String>> {
        match self.provider.as_str() {
            "elevenlabs" => self.elevenlabs_realtime(
                REALTIME_ENDPOINT,
                ONLINE_MAX_WORDS,
                Duration::from_secs(ONLINE_SAFETY_SECONDS as u64),
                job,
                start,
                on_limit,
            ),
            other => bail!("Unknown speech provider: {other}"),
        }
    }
    fn elevenlabs_realtime<C: StreamingRecording>(
        &self,
        endpoint: &str,
        max_words: usize,
        safety_limit: Duration,
        job: &Job,
        start: impl FnOnce() -> Result<C>,
        on_limit: impl FnOnce(),
    ) -> Result<Option<String>> {
        if job.cancel.is_cancelled() || job.stop.load(Ordering::Acquire) {
            return Ok(None);
        }
        let capture = start()?;
        let rate = capture.sample_rate();
        let mut resampler = resample::StreamResampler::new(rate)?;

        let url = realtime_url(endpoint, self.language.as_deref());
        let key = self.key.clone();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;

        runtime.block_on(async move {
            let mut request = url
                .as_str()
                .into_client_request()
                .context("Invalid ElevenLabs realtime URL")?;
            let mut key_header =
                HeaderValue::from_str(&key).context("Invalid ElevenLabs API key")?;
            key_header.set_sensitive(true);
            request.headers_mut().insert("xi-api-key", key_header);

            let opened = Instant::now();
            let connect = tokio::time::timeout(
                Duration::from_secs(15),
                tokio_tungstenite::connect_async(request),
            );
            let (ws_stream, _) = tokio::select! {
                biased;
                _ = cancelled_token(&job.cancel) => return Ok(None),
                res = connect => match res {
                    Ok(Ok(pair)) => pair,
                    Ok(Err(tokio_tungstenite::tungstenite::Error::Http(resp))) => {
                        let status = resp.status().as_u16();
                        let body = resp
                            .body()
                            .as_deref()
                            .map(|b| String::from_utf8_lossy(b).into_owned())
                            .unwrap_or_default();
                        bail!(refusal(status, &body))
                    }
                    Ok(Err(_)) => bail!("Could not reach ElevenLabs. Check the connection."),
                    Err(_) => bail!("ElevenLabs took too long to answer"),
                },
            };

            while !capture.flowing()
                && opened.elapsed() < WARM_UP
                && !job.stop.load(Ordering::Acquire)
                && !job.cancel.is_cancelled()
                && !capture.failed()
            {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            if job.cancel.is_cancelled() {
                return Ok(None);
            }
            if !job.stop.load(Ordering::Acquire) {
                let _ = job.events.try_send(Event::Listening);
            }

            let (mut ws_tx, mut ws_rx) = ws_stream.split();
            let mut acc = TranscriptAccumulator::default();
            let mut sent_audio = false;
            let mut limit_reached = false;
            let mut tick = tokio::time::interval(CHUNK_INTERVAL);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            let started = Instant::now();

            let mut capture = Some(capture);
            loop {
                tokio::select! {
                    biased;
                    _ = cancelled_token(&job.cancel) => {
                        drop(capture.take());
                        let _ = ws_tx.send(WsMessage::Close(None)).await;
                        return Ok(None);
                    }
                    _ = tick.tick() => {
                        let Some(cap) = capture.as_ref() else { break };
                        if cap.failed() {
                            drop(capture.take());
                            let _ = ws_tx.send(WsMessage::Close(None)).await;
                            bail!("Microphone disconnected. Your draft is safe.")
                        }
                        let raw = cap.drain_samples();
                        if !raw.is_empty() && cap.flowing() {
                            let pcm16k = resampler.push(&raw)?;
                            if !pcm16k.is_empty() {
                                sent_audio = true;
                                let payload = audio_chunk_json(&pcm16k, false);
                                if ws_tx.send(WsMessage::Text(payload)).await.is_err() {
                                    drop(capture.take());
                                    if !acc.text().is_empty() {
                                        break;
                                    }
                                    bail!("ElevenLabs connection closed unexpectedly")
                                }
                            }
                        }
                        if job.stop.load(Ordering::Acquire) || started.elapsed() >= safety_limit {
                            break;
                        }
                    }
                    msg = ws_rx.next() => {
                        match msg {
                            Some(Ok(WsMessage::Text(txt))) => {
                                match handle_server_message(&txt, &mut acc, false)? {
                                    ServerAction::Continue => {}
                                    ServerAction::Updated | ServerAction::Committed => {
                                        if acc.word_count() >= max_words {
                                            limit_reached = true;
                                            break;
                                        }
                                    }
                                }
                            }
                            Some(Ok(WsMessage::Ping(p))) => {
                                let _ = ws_tx.send(WsMessage::Pong(p)).await;
                            }
                            Some(Ok(WsMessage::Close(_))) | None => {
                                drop(capture.take());
                                if !acc.text().is_empty() {
                                    break;
                                }
                                bail!("ElevenLabs connection closed unexpectedly")
                            }
                            Some(Ok(_)) => {}
                            Some(Err(_)) => {
                                drop(capture.take());
                                if !acc.text().is_empty() {
                                    break;
                                }
                                bail!("Could not reach ElevenLabs. Check the connection.")
                            }
                        }
                    }
                }
            }

            if job.cancel.is_cancelled() {
                drop(capture.take());
                let _ = ws_tx.send(WsMessage::Close(None)).await;
                return Ok(None);
            }

            let tail_raw = if let Some(cap) = capture.take() {
                let flowing = cap.flowing();
                let failed = cap.failed();
                let raw = cap.drain_samples();
                drop(cap);
                if failed {
                    let _ = ws_tx.send(WsMessage::Close(None)).await;
                    bail!("Microphone disconnected. Your draft is safe.")
                }
                if flowing && !limit_reached { raw } else { Vec::new() }
            } else {
                Vec::new()
            };

            if limit_reached {
                on_limit();
            }
            let _ = job.events.try_send(Event::Finalizing);

            let mut tail = if !tail_raw.is_empty() {
                resampler.push(&tail_raw)?
            } else {
                Vec::new()
            };
            if !limit_reached && sent_audio {
                tail.extend(resampler.flush()?);
            }
            if !tail.is_empty() {
                sent_audio = true;
            }

            if sent_audio {
                let commit_payload = audio_chunk_json(&tail, true);
                let commit_sent = ws_tx.send(WsMessage::Text(commit_payload)).await.is_ok();
                if commit_sent && (acc.has_partial() || !tail.is_empty() || acc.text().is_empty()) {
                    let deadline = tokio::time::Instant::now() + FINAL_COMMIT_WAIT;
                    loop {
                        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
                        if remaining.is_zero() {
                            break;
                        }
                        tokio::select! {
                            biased;
                            _ = cancelled_token(&job.cancel) => {
                                let _ = ws_tx.send(WsMessage::Close(None)).await;
                                return Ok(None);
                            }
                            _ = tokio::time::sleep(remaining) => break,
                            msg = ws_rx.next() => {
                                match msg {
                                    Some(Ok(WsMessage::Text(txt))) => {
                                        match handle_server_message(&txt, &mut acc, true) {
                                            Ok(ServerAction::Committed) => break,
                                            Ok(_) => {}
                                            Err(_) => break,
                                        }
                                    }
                                    Some(Ok(WsMessage::Ping(p))) => {
                                        let _ = ws_tx.send(WsMessage::Pong(p)).await;
                                    }
                                    Some(Ok(WsMessage::Close(_))) | None | Some(Err(_)) => break,
                                    Some(Ok(_)) => {}
                                }
                            }
                        }
                    }
                }
            }

            let _ = ws_tx.send(WsMessage::Close(None)).await;
            if job.cancel.is_cancelled() {
                return Ok(None);
            }
            Ok(Some(acc.text()))
        })
    }
    fn elevenlabs(&self, wav: Vec<u8>, cancel: &Cancel) -> Result<String> {
        let boundary = format!("zeron-{:016x}", rand_u64());
        let fields = [("model_id", "scribe_v2"), ("tag_audio_events", "false")];
        let body = multipart(
            &boundary,
            &fields,
            ("file", "speech.wav", "audio/wav", &wav),
        );
        let mut key = reqwest::header::HeaderValue::from_str(&self.key)
            .map_err(|_| anyhow::anyhow!("Check the ElevenLabs API key in Settings → Voice"))?;
        key.set_sensitive(true);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        runtime.block_on(async move {
            let client = reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(15))
                .timeout(Duration::from_secs(90))
                .redirect(reqwest::redirect::Policy::none())
                .build()?;
            let request = client
                .post("https://api.elevenlabs.io/v1/speech-to-text")
                .header("xi-api-key", key)
                .header(
                    "content-type",
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(body)
                .send();
            let response = tokio::select! {
                biased;
                _ = cancelled_token(cancel) => bail!("Dictation cancelled"),
                response = request => response.map_err(|e| {
                    if e.is_timeout() {
                        anyhow::anyhow!("ElevenLabs took too long to answer")
                    } else {
                        anyhow::anyhow!("Could not reach ElevenLabs. Check the connection.")
                    }
                })?,
            };
            let status = response.status();
            let text = tokio::select! {
                biased;
                _ = cancelled_token(cancel) => bail!("Dictation cancelled"),
                text = response.text() => text?,
            };
            if !status.is_success() {
                bail!(refusal(status.as_u16(), &text))
            }
            #[derive(serde::Deserialize)]
            struct Transcript {
                text: String,
            }
            let transcript: Transcript = serde_json::from_str(&text)
                .map_err(|_| anyhow::anyhow!("ElevenLabs sent an answer Zeron can't read"))?;
            Ok(transcript.text.trim().to_owned())
        })
    }
}

/// What to tell the person when the provider says no.
fn refusal(status: u16, body: &str) -> String {
    let detail = serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|j| {
            j["detail"]["message"]
                .as_str()
                .or_else(|| j["detail"].as_str())
                .map(str::to_owned)
        })
        .unwrap_or_default();
    let quota =
        detail.to_lowercase().contains("quota") || detail.to_lowercase().contains("credits");
    match status {
        401 if quota => "ElevenLabs: this month's credits are used up.".into(),
        401 | 403 => "ElevenLabs refused the API key. Check it in Settings → Voice.".into(),
        402 => "ElevenLabs: this month's credits are used up.".into(),
        429 => "ElevenLabs is busy or the plan's limit is reached. Try again shortly.".into(),
        _ => format!("ElevenLabs could not transcribe this (error {status})."),
    }
}

/// 16 kHz mono 16-bit PCM WAV.
fn wav_16k(samples: &[f32]) -> Vec<u8> {
    let data = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&16_000u32.to_le_bytes());
    out.extend_from_slice(&32_000u32.to_le_bytes()); // bytes per second
    out.extend_from_slice(&2u16.to_le_bytes()); // block align
    out.extend_from_slice(&16u16.to_le_bytes()); // bits
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data.to_le_bytes());
    for s in samples {
        out.extend_from_slice(&((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
    }
    out
}

fn multipart(boundary: &str, fields: &[(&str, &str)], file: (&str, &str, &str, &[u8])) -> Vec<u8> {
    let mut out = Vec::new();
    for (name, value) in fields {
        out.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
            )
            .as_bytes(),
        );
    }
    let (name, filename, mime, bytes) = file;
    out.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"; filename=\"{filename}\"\r\nContent-Type: {mime}\r\n\r\n"
        )
        .as_bytes(),
    );
    out.extend_from_slice(bytes);
    out.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    out
}

fn rand_u64() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos()),
    );
    h.finish()
}

fn realtime_url(endpoint: &str, language: Option<&str>) -> String {
    let mut url = format!(
        "{endpoint}?model_id={REALTIME_MODEL}&audio_format=pcm_16000&commit_strategy=vad"
    );
    if let Some(lang) = language
        && !lang.is_empty()
    {
        url.push_str("&language_code=");
        url.push_str(lang);
    }
    url
}

fn audio_chunk_json(samples_16k: &[f32], commit: bool) -> String {
    let pcm = pcm16_le(samples_16k);
    let b64 = base64_encode(&pcm);
    serde_json::json!({
        "message_type": "input_audio_chunk",
        "audio_base_64": b64,
        "commit": commit,
        "sample_rate": 16_000,
    })
    .to_string()
}

fn pcm16_le(samples: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(samples.len() * 2);
    for &s in samples {
        out.extend_from_slice(&((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
    }
    out
}

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

#[derive(Default)]
struct TranscriptAccumulator {
    committed: Vec<String>,
    partial: String,
}
impl TranscriptAccumulator {
    fn on_partial(&mut self, text: &str) {
        self.partial = text.trim().to_owned();
    }
    fn on_committed(&mut self, text: &str) {
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            self.committed.push(trimmed.to_owned());
        }
        self.partial.clear();
    }
    fn has_partial(&self) -> bool {
        !self.partial.is_empty()
    }
    fn word_count(&self) -> usize {
        let committed_words: usize = self
            .committed
            .iter()
            .map(|s| s.split_whitespace().count())
            .sum();
        committed_words + self.partial.split_whitespace().count()
    }
    fn text(&self) -> String {
        let mut parts: Vec<&str> = self.committed.iter().map(|s| s.as_str()).collect();
        if !self.partial.is_empty() {
            parts.push(self.partial.as_str());
        }
        parts.join(" ")
    }
}

enum ServerAction {
    Continue,
    Updated,
    Committed,
}

fn handle_server_message(
    raw: &str,
    acc: &mut TranscriptAccumulator,
    finalizing: bool,
) -> Result<ServerAction> {
    let Ok(json) = serde_json::from_str::<serde_json::Value>(raw) else {
        return Ok(ServerAction::Continue);
    };
    let kind = json["message_type"].as_str().unwrap_or("");
    match kind {
        "session_started" => Ok(ServerAction::Continue),
        "partial_transcript" => {
            if let Some(text) = json["text"].as_str() {
                acc.on_partial(text);
                return Ok(ServerAction::Updated);
            }
            Ok(ServerAction::Continue)
        }
        "committed_transcript" | "committed_transcript_with_timestamps" => {
            if let Some(text) = json["text"].as_str() {
                acc.on_committed(text);
                return Ok(ServerAction::Committed);
            }
            Ok(ServerAction::Continue)
        }
        "commit_throttled" | "insufficient_audio_activity" => {
            if finalizing {
                Ok(ServerAction::Committed)
            } else {
                Ok(ServerAction::Continue)
            }
        }
        "auth_error"
        | "quota_exceeded"
        | "rate_limited"
        | "error"
        | "transcriber_error"
        | "input_error"
        | "unaccepted_terms"
        | "chunk_size_exceeded"
        | "session_time_limit_exceeded" => {
            if finalizing && !acc.text().is_empty() {
                return Ok(ServerAction::Committed);
            }
            let detail = json["error"]
                .as_str()
                .or_else(|| json["message"].as_str())
                .unwrap_or("");
            bail!(ws_error(kind, detail))
        }
        _ => Ok(ServerAction::Continue),
    }
}

fn ws_error(kind: &str, detail: &str) -> String {
    match kind {
        "auth_error" => {
            "ElevenLabs rejected the API key. Check it in Settings → Voice.".into()
        }
        "quota_exceeded" => {
            "Your ElevenLabs plan has run out of credits for dictation.".into()
        }
        "rate_limited" => {
            "ElevenLabs is rate-limiting requests. Try again in a moment.".into()
        }
        _ => {
            let trimmed = detail.trim();
            if trimmed.is_empty() {
                "ElevenLabs couldn't transcribe this recording.".into()
            } else {
                format!("ElevenLabs couldn't transcribe this recording: {trimmed}")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32},
        mpsc,
    };

    struct MockStreamingCapture {
        samples: Mutex<Vec<f32>>,
        flowing: AtomicBool,
        failed: AtomicBool,
    }
    impl StreamingRecording for MockStreamingCapture {
        fn sample_rate(&self) -> u32 {
            16_000
        }
        fn flowing(&self) -> bool {
            self.flowing.load(Ordering::Acquire)
        }
        fn failed(&self) -> bool {
            self.failed.load(Ordering::Acquire)
        }
        fn drain_samples(&self) -> Vec<f32> {
            std::mem::take(&mut *self.samples.lock().unwrap())
        }
    }
    #[test]
    fn keys_are_kept_privately_and_trimmed() {
        let dir = tempfile::tempdir().unwrap();
        assert!(key(dir.path()).is_none());
        assert!(save_key(dir.path(), "   ").is_err());
        assert!(save_key(dir.path(), "two words").is_err());
        save_key(dir.path(), "  sk_abc123\n").unwrap();
        assert_eq!(key(dir.path()).as_deref(), Some("sk_abc123"));
        save_key(dir.path(), "sk_updated").unwrap();
        assert_eq!(key(dir.path()).as_deref(), Some("sk_updated"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.path().join(KEY_FILE))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }
    #[test]
    fn wav_header_describes_16k_mono_pcm() {
        let wav = wav_16k(&[0.0, 1.0, -1.0]);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..16], b"WAVEfmt ");
        assert_eq!(u32::from_le_bytes(wav[24..28].try_into().unwrap()), 16_000);
        assert_eq!(u32::from_le_bytes(wav[40..44].try_into().unwrap()), 6);
        assert_eq!(wav.len(), 44 + 6);
        assert_eq!(i16::from_le_bytes([wav[46], wav[47]]), 32767);
    }
    #[test]
    fn refusals_read_as_what_to_do() {
        assert!(
            refusal(
                401,
                r#"{"detail":{"status":"invalid_api_key","message":"Invalid API key"}}"#
            )
            .contains("API key")
        );
        assert!(refusal(401, r#"{"detail":{"status":"quota_exceeded","message":"This request exceeds your quota"}}"#).contains("credits"));
        assert!(refusal(500, "").contains("500"));
    }
    #[test]
    fn multipart_carries_fields_then_the_file() {
        let body = multipart(
            "b",
            &[("model_id", "scribe_v2")],
            ("file", "a.wav", "audio/wav", b"RIFF"),
        );
        let text = String::from_utf8_lossy(&body);
        assert!(text.starts_with(
            "--b\r\nContent-Disposition: form-data; name=\"model_id\"\r\n\r\nscribe_v2\r\n"
        ));
        assert!(
            text.contains("filename=\"a.wav\"\r\nContent-Type: audio/wav\r\n\r\nRIFF\r\n--b--\r\n")
        );
    }
    #[test]
    fn base64_encodes_standard_vectors() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
    }
    #[test]
    fn accumulator_tracks_committed_and_partial_words() {
        let mut acc = TranscriptAccumulator::default();
        acc.on_partial("hello world");
        assert_eq!(acc.word_count(), 2);
        acc.on_committed("hello world again");
        assert_eq!(acc.word_count(), 3);
        acc.on_partial("next sentence");
        assert_eq!(acc.word_count(), 5);
        assert_eq!(acc.text(), "hello world again next sentence");
    }
    #[test]
    fn realtime_stops_at_word_limit_and_triggers_sfx_callback() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        let (addr, server_handle) = rt.block_on(async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let handle = tokio::spawn(async move {
                let (stream, _) = listener.accept().await.unwrap();
                let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
                ws.send(WsMessage::Text(
                    r#"{"message_type":"session_started","session_id":"s1"}"#.into(),
                ))
                .await
                .unwrap();

                while let Some(Ok(msg)) = ws.next().await {
                    if let WsMessage::Text(txt) = msg {
                        let v: serde_json::Value = serde_json::from_str(&txt).unwrap();
                        if v["commit"].as_bool() == Some(true) {
                            ws.send(WsMessage::Text(
                                r#"{"message_type":"committed_transcript","text":"one two three four five"}"#.into(),
                            ))
                            .await
                            .unwrap();
                            break;
                        } else {
                            ws.send(WsMessage::Text(
                                r#"{"message_type":"partial_transcript","text":"one two three four five"}"#.into(),
                            ))
                            .await
                            .unwrap();
                        }
                    }
                }
            });
            (addr, handle)
        });

        let cloud = Cloud {
            provider: "elevenlabs".into(),
            key: "sk_test".into(),
            language: None,
        };
        let (events_tx, events_rx) = mpsc::sync_channel(8);
        let job = Job {
            dir: Default::default(),
            stop: Arc::new(AtomicBool::new(false)),
            cancel: Cancel::new(),
            level: Arc::new(AtomicU32::new(0)),
            device: None,
            events: events_tx,
        };
        let limit_fired = Arc::new(AtomicBool::new(false));
        let limit_flag = limit_fired.clone();
        let endpoint = format!("ws://{addr}/v1/speech-to-text/realtime");
        let result = cloud
            .elevenlabs_realtime(
                &endpoint,
                5,
                Duration::from_secs(30),
                &job,
                || {
                    Ok(MockStreamingCapture {
                        samples: Mutex::new(vec![0.2; 1_600]),
                        flowing: AtomicBool::new(true),
                        failed: AtomicBool::new(false),
                    })
                },
                move || {
                    limit_flag.store(true, Ordering::Release);
                },
            )
            .unwrap();

        rt.block_on(server_handle).unwrap();
        assert_eq!(result.as_deref(), Some("one two three four five"));
        assert!(limit_fired.load(Ordering::Acquire));
        assert!(matches!(events_rx.try_recv().unwrap(), Event::Listening));
        assert!(matches!(events_rx.try_recv().unwrap(), Event::Finalizing));
    }
}
