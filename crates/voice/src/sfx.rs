//! Subtle audio cues for dictation (e.g., when a word limit is reached).
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

/// Plays a gentle two-tone chime on a background thread when real-time
/// dictation automatically stops at the word limit. Never blocks or fails
/// the dictation if no audio output device is available.
pub(crate) fn play_limit_reached() {
    let _ = std::thread::Builder::new()
        .name("dictation-sfx".into())
        .spawn(|| {
            let _ = play_chime();
        });
}

fn play_chime() -> anyhow::Result<()> {
    let device = cpal::default_host()
        .default_output_device()
        .ok_or_else(|| anyhow::anyhow!("No output device"))?;
    let config = device.default_output_config()?;
    let rate = config.sample_rate();
    let channels = (config.channels() as usize).max(1);
    let samples = Arc::new(synthesize_chime(rate));
    let cursor = Arc::new(AtomicUsize::new(0));
    let total = samples.len();

    let err = |_| {};
    macro_rules! stream {
        ($sample:ty) => {{
            let samples = samples.clone();
            let cursor = cursor.clone();
            device.build_output_stream(
                &config.config(),
                move |out: &mut [$sample], _| {
                    let mut pos = cursor.load(Ordering::Relaxed);
                    for frame in out.chunks_mut(channels) {
                        let v = if pos < samples.len() {
                            let s = samples[pos];
                            pos += 1;
                            s
                        } else {
                            0.0
                        };
                        frame.fill(<$sample as cpal::Sample>::from_sample(v));
                    }
                    cursor.store(pos, Ordering::Release);
                },
                err,
                None,
            )?
        }};
    }
    let stream = match config.sample_format() {
        cpal::SampleFormat::F32 => stream!(f32),
        cpal::SampleFormat::F64 => stream!(f64),
        cpal::SampleFormat::I16 => stream!(i16),
        cpal::SampleFormat::I32 => stream!(i32),
        cpal::SampleFormat::U16 => stream!(u16),
        _ => anyhow::bail!("Unsupported output format"),
    };
    stream.play()?;

    let duration_ms = ((total as u64 * 1000) / (rate as u64).max(1)) + 120;
    std::thread::sleep(Duration::from_millis(duration_ms.min(1000)));
    Ok(())
}

/// Two soft descending sine tones (E5 -> C5) with smooth fade-in/out envelopes.
fn synthesize_chime(rate: u32) -> Vec<f32> {
    let rate_f = rate.max(8_000) as f32;
    let note1 = (0.095 * rate_f) as usize;
    let gap = (0.025 * rate_f) as usize;
    let note2 = (0.115 * rate_f) as usize;
    let mut out = Vec::with_capacity(note1 + gap + note2);
    append_tone(&mut out, rate_f, 659.25, note1, 0.16);
    out.resize(out.len() + gap, 0.0);
    append_tone(&mut out, rate_f, 523.25, note2, 0.16);
    out
}

fn append_tone(out: &mut Vec<f32>, rate: f32, hz: f32, frames: usize, gain: f32) {
    if frames == 0 {
        return;
    }
    let attack = (0.012 * rate) as usize;
    let release = (0.035 * rate) as usize;
    for i in 0..frames {
        let env = if i < attack {
            i as f32 / attack.max(1) as f32
        } else if i + release >= frames {
            (frames - i) as f32 / release.max(1) as f32
        } else {
            1.0
        };
        let phase = std::f32::consts::TAU * hz * (i as f32) / rate;
        out.push(phase.sin() * gain * env);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chime_is_bounded_and_non_empty() {
        let samples = synthesize_chime(48_000);
        assert!(samples.len() > 8_000 && samples.len() < 20_000);
        let peak = samples.iter().fold(0.0_f32, |m, &s| m.max(s.abs()));
        assert!(peak > 0.1 && peak <= 0.2, "peak={peak}");
        assert_eq!(samples[0], 0.0);
    }
}
