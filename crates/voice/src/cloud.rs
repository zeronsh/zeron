//! Online speech recognition: the recording goes to a provider (ElevenLabs
//! Scribe) with the person's own API key, which stays in the model's folder
//! on this device, readable by them alone.
use anyhow::{Result, bail};
use std::{fs::OpenOptions, io::Write, path::Path, time::Duration};

use crate::{Cancel, Manifest, cancelled_token, resample};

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
}
impl Cloud {
    pub(crate) fn load(dir: &Path, m: &Manifest) -> Result<Self> {
        let Some(provider) = m.cloud.clone() else {
            bail!("{} isn't an online model", m.name)
        };
        let Some(key) = key(dir) else {
            bail!("Add your {} API key in Settings → Voice.", m.name)
        };
        Ok(Self { provider, key })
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

#[cfg(test)]
mod tests {
    use super::*;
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
}
