//! Cloud speech-to-text providers, modelled on Handy Cloud.
//!
//! Audio is captured locally, resampled to 16 kHz mono PCM16 WAV and sent to
//! the selected provider. Only provider-specific request shapes live here.

use anyhow::{Context, Result, anyhow, bail};
use reqwest::{Response, header};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::resample;

const SAMPLE_RATE: u32 = 16_000;
const ASSEMBLYAI_TIMEOUT: Duration = Duration::from_secs(180);

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Protocol {
    OpenAi,
    GoogleGemini,
    XAi,
    Deepgram,
    AssemblyAi,
    ElevenLabs,
}

#[derive(Serialize, Clone, Debug)]
pub struct Provider {
    pub id: &'static str,
    pub label: &'static str,
    pub protocol: Protocol,
    pub base_url: &'static str,
    pub default_model: &'static str,
    pub models: &'static [&'static str],
    pub allow_base_url_edit: bool,
    pub allow_model_edit: bool,
    pub api_key_required: bool,
    pub api_key_url: Option<&'static str>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct CloudConfig {
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub api_key: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub base_url: String,
}

#[derive(Clone, Debug)]
pub struct Resolved {
    pub provider: Provider,
    pub api_key: String,
    pub model: String,
    pub base_url: String,
}

fn built_in(
    id: &'static str,
    label: &'static str,
    protocol: Protocol,
    base_url: &'static str,
    default_model: &'static str,
    models: &'static [&'static str],
    api_key_url: Option<&'static str>,
) -> Provider {
    Provider {
        id,
        label,
        protocol,
        base_url,
        default_model,
        models,
        allow_base_url_edit: false,
        allow_model_edit: false,
        api_key_required: true,
        api_key_url,
    }
}

pub fn providers() -> Vec<Provider> {
    vec![
        built_in(
            "openai",
            "OpenAI",
            Protocol::OpenAi,
            "https://api.openai.com/v1",
            "gpt-4o-mini-transcribe",
            &["gpt-4o-mini-transcribe", "gpt-4o-transcribe", "whisper-1"],
            Some("https://platform.openai.com/api-keys"),
        ),
        built_in(
            "gemini",
            "Google Gemini",
            Protocol::GoogleGemini,
            "https://generativelanguage.googleapis.com/v1beta",
            "gemini-transcribe-1",
            &["gemini-transcribe-1", "gemini-2.5-flash", "gemini-2.5-pro"],
            Some("https://aistudio.google.com/app/apikey"),
        ),
        built_in(
            "groq",
            "Groq",
            Protocol::OpenAi,
            "https://api.groq.com/openai/v1",
            "whisper-large-v3-turbo",
            &["whisper-large-v3-turbo", "whisper-large-v3"],
            Some("https://console.groq.com/keys"),
        ),
        built_in(
            "mistral",
            "Mistral",
            Protocol::OpenAi,
            "https://api.mistral.ai/v1",
            "voxtral-mini-transcribe-3",
            &[
                "voxtral-mini-transcribe-3",
                "voxtral-small-transcribe-3",
                "voxtral-mini-transcribe-latest",
            ],
            Some("https://console.mistral.ai/api-keys"),
        ),
        built_in(
            "xai",
            "xAI (Grok)",
            Protocol::XAi,
            "https://api.grok.com",
            "grok-voice-transcribe-2.0",
            &["grok-voice-transcribe-2.0"],
            Some("https://console.x.ai/team/default/api-keys"),
        ),
        built_in(
            "deepgram",
            "Deepgram",
            Protocol::Deepgram,
            "https://api.deepgram.com",
            "nova-3",
            &["nova-3", "nova-2", "enhanced", "base"],
            Some("https://console.deepgram.com/project/default/api-keys"),
        ),
        built_in(
            "assemblyai",
            "AssemblyAI",
            Protocol::AssemblyAi,
            "https://api.assemblyai.com",
            "assemblyai-stt-3-7",
            &["assemblyai-stt-3-7", "universal-2"],
            Some("https://www.assemblyai.com/app/account"),
        ),
        built_in(
            "elevenlabs",
            "ElevenLabs",
            Protocol::ElevenLabs,
            "https://api.elevenlabs.io",
            "scribe_v3",
            &["scribe_v3", "scribe_v2"],
            Some("https://elevenlabs.io/app/settings/api-keys"),
        ),
        Provider {
            id: "custom",
            label: "Custom (OpenAI compatible)",
            protocol: Protocol::OpenAi,
            base_url: "http://localhost:8000/v1",
            default_model: "",
            models: &[],
            allow_base_url_edit: true,
            allow_model_edit: true,
            api_key_required: false,
            api_key_url: None,
        },
    ]
}

pub fn provider(id: &str) -> Option<Provider> {
    providers().into_iter().find(|p| p.id == id)
}

pub fn resolve(config: &CloudConfig) -> Result<Resolved> {
    let id = config.provider.trim();
    let provider = provider(id).ok_or_else(|| anyhow!("No such speech provider: {id}"))?;
    let model = config.model.trim().to_string();
    if model.is_empty() {
        bail!("No model is selected for {}", provider.label);
    }
    let base_url = if provider.allow_base_url_edit {
        let url = config.base_url.trim();
        if url.is_empty() {
            bail!("No endpoint is configured for {}", provider.label);
        }
        url.to_string()
    } else {
        provider.base_url.to_string()
    };
    let api_key = config.api_key.trim().to_string();
    if api_key.is_empty() && provider.api_key_required {
        bail!("An API key is required for {}", provider.label);
    }
    Ok(Resolved {
        provider,
        api_key,
        model,
        base_url,
    })
}

pub fn validate(config: &CloudConfig) -> Result<()> {
    resolve(config).map(|_| ())
}

pub fn transcribe(
    config: &CloudConfig,
    samples: Vec<f32>,
    rate: u32,
    cancel: &AtomicBool,
) -> Result<String> {
    let config = resolve(config)?;
    if samples.is_empty() {
        return Ok(String::new());
    }
    if cancel.load(Ordering::Acquire) {
        bail!("Transcription cancelled");
    }
    let samples = resample::for_model(samples, rate)?;
    let wav = encode_wav(&samples);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime
        .block_on(async {
            let client = reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(15))
                .timeout(Duration::from_secs(120))
                .user_agent(concat!("Zeron/", env!("CARGO_PKG_VERSION")))
                .build()?;
            tokio::select! {
                biased;
                _ = cancelled(cancel) => bail!("Transcription cancelled"),
                result = request(&client, &config, &wav) => result,
            }
        })
        .with_context(|| format!("{} transcription failed", config.provider.label))
}

async fn cancelled(cancel: &AtomicBool) {
    while !cancel.load(Ordering::Acquire) {
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
}

async fn request(client: &reqwest::Client, config: &Resolved, wav: &[u8]) -> Result<String> {
    let text = match config.provider.protocol {
        Protocol::OpenAi => transcribe_openai(client, config, wav).await,
        Protocol::GoogleGemini => transcribe_gemini(client, config, wav).await,
        Protocol::XAi => transcribe_xai(client, config, wav).await,
        Protocol::Deepgram => transcribe_deepgram(client, config, wav).await,
        Protocol::AssemblyAi => transcribe_assemblyai(client, config, wav).await,
        Protocol::ElevenLabs => transcribe_elevenlabs(client, config, wav).await,
    }?;
    Ok(text.trim().to_string())
}

async fn transcribe_openai(
    client: &reqwest::Client,
    config: &Resolved,
    wav: &[u8],
) -> Result<String> {
    let url = format!(
        "{}/audio/transcriptions",
        config.base_url.trim_end_matches('/')
    );
    let fields = [("model", config.model.as_str())];
    let bearer = (!config.api_key.is_empty()).then_some(config.api_key.as_str());
    let response = post_multipart(client, &url, &fields, wav, bearer).await?;
    let body = response_json(response, config.provider.label).await?;
    extract_text_field(&body, "/text")
        .ok_or_else(|| anyhow!("{} returned no transcript", config.provider.label))
}

async fn transcribe_xai(client: &reqwest::Client, config: &Resolved, wav: &[u8]) -> Result<String> {
    let url = format!("{}/v1/stt", config.base_url.trim_end_matches('/'));
    let fields = [("model", config.model.as_str()), ("format", "true")];
    let response = post_multipart(client, &url, &fields, wav, Some(&config.api_key)).await?;
    let body = response_json(response, config.provider.label).await?;
    extract_text_field(&body, "/text")
        .ok_or_else(|| anyhow!("{} returned no transcript", config.provider.label))
}

async fn transcribe_elevenlabs(
    client: &reqwest::Client,
    config: &Resolved,
    wav: &[u8],
) -> Result<String> {
    let url = format!(
        "{}/v1/speech-to-text",
        config.base_url.trim_end_matches('/')
    );
    let fields = [("model_id", config.model.as_str())];
    let (boundary, body) = multipart(&fields, wav);
    let response = client
        .post(url)
        .header("xi-api-key", &config.api_key)
        .header(
            header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(body)
        .send()
        .await?;
    let body = response_json(response, config.provider.label).await?;
    extract_text_field(&body, "/text")
        .ok_or_else(|| anyhow!("{} returned no transcript", config.provider.label))
}

async fn transcribe_deepgram(
    client: &reqwest::Client,
    config: &Resolved,
    wav: &[u8],
) -> Result<String> {
    let url = format!(
        "{}/v1/listen?model={}&smart_format=true&punctuate=true",
        config.base_url.trim_end_matches('/'),
        urlencode(&config.model)
    );
    let response = client
        .post(url)
        .header(header::AUTHORIZATION, format!("Token {}", config.api_key))
        .header(header::CONTENT_TYPE, "audio/wav")
        .body(wav.to_vec())
        .send()
        .await?;
    let body = response_json(response, config.provider.label).await?;
    extract_text_field(&body, "/results/channels/0/alternatives/0/transcript")
        .ok_or_else(|| anyhow!("{} returned no transcript", config.provider.label))
}

async fn transcribe_gemini(
    client: &reqwest::Client,
    config: &Resolved,
    wav: &[u8],
) -> Result<String> {
    let url = format!(
        "{}/models/{}:generateContent",
        config.base_url.trim_end_matches('/'),
        config.model
    );
    let mut parts = vec![json!({
        "inlineData": {
            "mimeType": "audio/wav",
            "data": base64_encode(wav),
        }
    })];
    if !config.model.starts_with("gemini-transcribe") {
        parts.push(json!({
            "text": "Transcribe the speech in this audio verbatim. Return only the transcript, with no commentary or quotes."
        }));
    }
    let request_body = json!({
        "contents": [{ "parts": parts }]
    });
    let response = client
        .post(url)
        .header("x-goog-api-key", &config.api_key)
        .json(&request_body)
        .send()
        .await?;
    let body = response_json(response, config.provider.label).await?;
    gemini_text(&body).ok_or_else(|| anyhow!("{} returned no transcript", config.provider.label))
}

async fn transcribe_assemblyai(
    client: &reqwest::Client,
    config: &Resolved,
    wav: &[u8],
) -> Result<String> {
    let base = config.base_url.trim_end_matches('/');
    let upload = response_json(
        client
            .post(format!("{base}/v2/upload"))
            .header(header::AUTHORIZATION, &config.api_key)
            .header(header::CONTENT_TYPE, "application/octet-stream")
            .body(wav.to_vec())
            .send()
            .await?,
        "AssemblyAI upload",
    )
    .await?;
    let upload_url = extract_text_field(&upload, "/upload_url")
        .ok_or_else(|| anyhow!("AssemblyAI upload returned no URL"))?;

    let request_body = json!({
        "audio_url": upload_url,
        "speech_models": [config.model.as_str()],
        "language_detection": true,
    });
    let submitted = response_json(
        client
            .post(format!("{base}/v2/transcript"))
            .header(header::AUTHORIZATION, &config.api_key)
            .json(&request_body)
            .send()
            .await?,
        "AssemblyAI",
    )
    .await?;
    let id = extract_text_field(&submitted, "/id")
        .ok_or_else(|| anyhow!("AssemblyAI returned no transcript id"))?;

    let poll_url = format!("{base}/v2/transcript/{id}");
    let deadline = Instant::now() + ASSEMBLYAI_TIMEOUT;
    loop {
        let result = response_json(
            client
                .get(&poll_url)
                .header(header::AUTHORIZATION, &config.api_key)
                .send()
                .await?,
            "AssemblyAI",
        )
        .await?;
        match result.get("status").and_then(Value::as_str) {
            Some("completed") => {
                return extract_text_field(&result, "/text")
                    .ok_or_else(|| anyhow!("AssemblyAI returned no transcript"));
            }
            Some("error") => {
                let error = result
                    .get("error")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown error");
                bail!("AssemblyAI transcription failed: {error}");
            }
            _ if Instant::now() >= deadline => bail!("AssemblyAI transcription timed out"),
            _ => tokio::time::sleep(Duration::from_secs(1)).await,
        }
    }
}

async fn post_multipart(
    client: &reqwest::Client,
    url: &str,
    fields: &[(&str, &str)],
    wav: &[u8],
    bearer: Option<&str>,
) -> Result<Response> {
    let (boundary, body) = multipart(fields, wav);
    let mut request = client
        .post(url)
        .header(
            header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(body);
    if let Some(key) = bearer {
        request = request.bearer_auth(key);
    }
    Ok(request.send().await?)
}

fn multipart(fields: &[(&str, &str)], wav: &[u8]) -> (String, Vec<u8>) {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let boundary = format!("----zeron-voice-{nanos}");
    let mut body = Vec::with_capacity(wav.len() + 512);
    for (name, value) in fields {
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
            )
            .as_bytes(),
        );
    }
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"zeron.wav\"\r\nContent-Type: audio/wav\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(wav);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    (boundary, body)
}

async fn response_json(response: Response, provider: &str) -> Result<Value> {
    let status = response.status();
    let body = response.text().await.unwrap_or_default();
    if !status.is_success() {
        bail!("{provider} error ({status}): {}", excerpt(&body));
    }
    serde_json::from_str(&body)
        .with_context(|| format!("{provider} returned invalid JSON: {}", excerpt(&body)))
}

fn excerpt(body: &str) -> String {
    let flat = body.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() > 500 {
        format!("{}…", flat.chars().take(500).collect::<String>())
    } else if flat.is_empty() {
        "empty response".to_string()
    } else {
        flat
    }
}

fn extract_text_field(value: &Value, pointer: &str) -> Option<String> {
    value
        .pointer(pointer)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

fn gemini_text(value: &Value) -> Option<String> {
    let parts = value
        .pointer("/candidates/0/content/parts")
        .and_then(Value::as_array)?;
    let mut text = String::new();
    for part in parts {
        if part.get("thought").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        if let Some(chunk) = part.get("text").and_then(Value::as_str) {
            text.push_str(chunk);
        }
    }
    let text = text.trim().to_string();
    (!text.is_empty()).then_some(text)
}

fn urlencode(value: &str) -> String {
    let mut encoded = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            encoded.push(byte as char);
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

fn encode_wav(samples: &[f32]) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    out.extend_from_slice(&(SAMPLE_RATE * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for &sample in samples {
        let value = (sample.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
        out.extend_from_slice(&value.to_le_bytes());
    }
    out
}

fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0];
        let b1 = chunk.get(1).copied().unwrap_or(0);
        let b2 = chunk.get(2).copied().unwrap_or(0);
        out.push(TABLE[(b0 >> 2) as usize] as char);
        out.push(TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(b2 & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn provider_catalog_matches_handy_cloud() {
        let list = providers();
        let ids: Vec<_> = list.iter().map(|p| p.id).collect();
        assert_eq!(
            ids,
            [
                "openai",
                "gemini",
                "groq",
                "mistral",
                "xai",
                "deepgram",
                "assemblyai",
                "elevenlabs",
                "custom"
            ]
        );
        let gemini = provider("gemini").unwrap();
        assert_eq!(gemini.protocol, Protocol::GoogleGemini);
        assert_eq!(gemini.default_model, "gemini-transcribe-1");
        let xai = provider("xai").unwrap();
        assert_eq!(xai.protocol, Protocol::XAi);
        assert_eq!(xai.base_url, "https://api.grok.com");
        assert_eq!(xai.default_model, "grok-voice-transcribe-2.0");
        let custom = provider("custom").unwrap();
        assert!(custom.allow_base_url_edit && custom.allow_model_edit);
        assert!(!custom.api_key_required);
        let json = serde_json::to_value(&list).unwrap();
        assert_eq!(json[0]["api_key_required"], true);
        assert_eq!(json[0]["protocol"], "open_ai");
    }

    #[test]
    fn resolve_asks_for_keys_and_uses_canonical_endpoints() {
        let mut config = CloudConfig {
            provider: "openai".into(),
            model: "gpt-4o-mini-transcribe".into(),
            api_key: String::new(),
            base_url: "https://example.com/v1".into(),
        };
        let error = resolve(&config).unwrap_err().to_string();
        assert!(error.contains("API key"), "unexpected error: {error}");

        config.api_key = "  sk-test  ".into();
        let resolved = resolve(&config).unwrap();
        assert_eq!(resolved.base_url, "https://api.openai.com/v1");
        assert_eq!(resolved.api_key, "sk-test");

        let custom = CloudConfig {
            provider: "custom".into(),
            model: "whisper-1".into(),
            api_key: String::new(),
            base_url: "http://localhost:9000/v1".into(),
        };
        let resolved = resolve(&custom).unwrap();
        assert_eq!(resolved.base_url, "http://localhost:9000/v1");
        assert!(resolved.api_key.is_empty());

        let missing_model = CloudConfig {
            provider: "custom".into(),
            model: "   ".into(),
            api_key: String::new(),
            base_url: "http://localhost:9000/v1".into(),
        };
        assert!(resolve(&missing_model).is_err());
    }

    #[test]
    fn wav_is_16khz_mono_pcm16() {
        let bytes = encode_wav(&[0.0, 0.5, -0.5]);
        let reader = hound::WavReader::new(Cursor::new(bytes)).unwrap();
        let spec = reader.spec();
        assert_eq!(spec.sample_rate, 16_000);
        assert_eq!(spec.channels, 1);
        assert_eq!(spec.bits_per_sample, 16);
        let samples: Vec<i16> = reader.into_samples::<i16>().map(|s| s.unwrap()).collect();
        assert_eq!(samples, [0, 16383, -16383]);
    }

    #[test]
    fn base64_encodes_standard_vectors() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"hello"), "aGVsbG8=");
    }

    #[test]
    fn multipart_puts_metadata_before_the_file() {
        let (boundary, body) = multipart(&[("model", "whisper-1"), ("format", "true")], b"RIFF");
        let text = String::from_utf8_lossy(&body);
        assert!(text.starts_with(&format!("--{boundary}\r\n")));
        let model = text.find("name=\"model\"").unwrap();
        let format = text.find("name=\"format\"").unwrap();
        let file = text.find("name=\"file\"").unwrap();
        assert!(model < format && format < file);
        assert!(text.contains("filename=\"zeron.wav\""));
        assert!(text.ends_with(&format!("\r\n--{boundary}--\r\n")));
        assert!(body.windows(4).any(|w| w == b"RIFF"));
    }

    #[test]
    fn extracts_provider_text_shapes() {
        assert_eq!(
            extract_text_field(&json!({"text": " hello "}), "/text"),
            Some("hello".to_string())
        );
        assert_eq!(
            extract_text_field(
                &json!({"results":{"channels":[{"alternatives":[{"transcript":"salut"}]}]}}),
                "/results/channels/0/alternatives/0/transcript"
            ),
            Some("salut".to_string())
        );
        assert_eq!(
            gemini_text(&json!({"candidates":[{"content":{"parts":[{"text":"bonjour"}]}}]})),
            Some("bonjour".to_string())
        );
        assert_eq!(
            gemini_text(
                &json!({"candidates":[{"content":{"parts":[{"text":"thinking","thought":true},{"text":"done"}]}}]})
            ),
            Some("done".to_string())
        );
    }
}
