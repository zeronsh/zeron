use super::*;

fn clip(wav: &[u8]) -> (Vec<f32>, u32) {
    let wav = hound::WavReader::new(wav).unwrap();
    let rate = wav.spec().sample_rate;
    let samples = wav
        .into_samples::<i16>()
        .map(|s| s.unwrap() as f32 / 32768.)
        .collect();
    (samples, rate)
}

#[test]
#[ignore = "downloads the models"]
fn model_each_transcribes_english_and_french() {
    let root = std::env::var_os("ZERON_VOICE_MODELS")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("zeron-voice"));
    for m in models() {
        let dir = root.join(&m.id);
        if !m.installed(&dir) {
            m.download(&dir, &AtomicBool::new(false), |_| {}).unwrap();
        }
        for load in ["first load", "reload"] {
            let started = Instant::now();
            drop(Recognizer::load(&dir).unwrap());
            println!("{}: {load} {:?}", m.name, started.elapsed());
        }
        let mut model = Recognizer::load(&dir).unwrap();
        if m.files
            .iter()
            .any(|f| f.role.as_deref() == Some("language"))
        {
            model.speaks(&["de", "en"]);
            let (samples, rate) = clip(include_bytes!("../testdata/en-fleurs-1548.wav"));
            let short = samples[..rate as usize * 5 / 2].to_vec();
            let text = model.transcribe(short, rate).unwrap();
            println!("{}: short clip: {text}", m.name);
            assert!(
                text.to_lowercase().contains("when you call"),
                "{}: {text:?}",
                m.name
            );
        }
        model.speaks(&["en"]);
        for (wav, says) in [
            (
                &include_bytes!("../testdata/en-fleurs-1548.wav")[..],
                [
                    "when you call someone who is thousands of miles away",
                    "you are using a satellite",
                ],
            ),
            (
                &include_bytes!("../testdata/fr-fleurs-1570.wav")[..],
                [
                    "pouvoir de déroger aux lois fiscales",
                    "droits de douane entre les états",
                ],
            ),
        ] {
            let (samples, rate) = clip(wav);
            let started = Instant::now();
            let text = model.transcribe(samples, rate).unwrap();
            println!("{}: {:?}: {text}", m.name, started.elapsed());
            assert!(
                text.starts_with(char::is_uppercase) && text.ends_with('.'),
                "{}: {text:?}",
                m.name
            );
            let heard = text.to_lowercase().replace(',', "");
            for words in says {
                assert!(
                    heard.contains(words),
                    "{}: {words:?} not in {text:?}",
                    m.name
                );
            }
        }
    }
}
