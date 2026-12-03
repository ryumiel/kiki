use kiki_speech::{
    AudioChunk, RecipientClass, RecognitionOutcome, RecognizerBackend, SessionConfig,
};

const PHRASE: &str = "start conversation";
const GRAMMAR: &str = r#"["start conversation","[unk]"]"#;

#[cfg(any(windows, target_os = "macos"))]
#[derive(Clone)]
pub(crate) struct LocalStartRecognizer {
    backend: std::sync::Arc<dyn RecognizerBackend>,
    minimum: f32,
}

#[cfg(any(windows, target_os = "macos"))]
impl LocalStartRecognizer {
    pub(crate) fn share(
        backend: Box<dyn RecognizerBackend>,
        minimum: f32,
    ) -> (Box<dyn RecognizerBackend>, Self) {
        let backend = std::sync::Arc::from(backend);
        let radio = Box::new(SharedBackend(std::sync::Arc::clone(&backend)));
        (radio, Self { backend, minimum })
    }

    pub(super) async fn assess(&self, epoch: u64, pcm: &[i16]) -> StartAssessment {
        assess(
            recognize(self.backend.as_ref(), epoch, pcm).await,
            self.minimum,
        )
    }
}

#[cfg(any(windows, target_os = "macos"))]
struct SharedBackend(std::sync::Arc<dyn RecognizerBackend>);

#[cfg(any(windows, target_os = "macos"))]
#[async_trait::async_trait]
impl RecognizerBackend for SharedBackend {
    async fn start_session(
        &self,
        config: SessionConfig,
    ) -> Result<kiki_speech::SessionHandle, kiki_speech::SpeechError> {
        self.0.start_session(config).await
    }

    fn push_audio(
        &self,
        session: &kiki_speech::SessionHandle,
        chunk: &AudioChunk,
    ) -> Result<(), kiki_speech::SpeechError> {
        self.0.push_audio(session, chunk)
    }

    async fn swap_grammar(
        &self,
        session: &kiki_speech::SessionHandle,
        grammar_json: &str,
    ) -> Result<(), kiki_speech::SpeechError> {
        self.0.swap_grammar(session, grammar_json).await
    }

    async fn partial_result(
        &self,
        session: &kiki_speech::SessionHandle,
    ) -> Result<String, kiki_speech::SpeechError> {
        self.0.partial_result(session).await
    }

    async fn end_session(
        &self,
        session: kiki_speech::SessionHandle,
    ) -> Result<RecognitionOutcome, kiki_speech::SpeechError> {
        self.0.end_session(session).await
    }

    async fn health_check(&self) -> kiki_speech::BackendHealthStatus {
        self.0.health_check().await
    }
}

pub(super) struct StartAssessment {
    #[cfg(windows)]
    pub(super) has_result: bool,
    pub(super) exact: bool,
    pub(super) score_passed: bool,
}

impl StartAssessment {
    pub(super) fn accepted(&self) -> bool {
        self.exact && self.score_passed
    }
}

fn assess(value: Option<StartRecognition>, minimum: f32) -> StartAssessment {
    StartAssessment {
        #[cfg(windows)]
        has_result: value.is_some(),
        exact: value.as_ref().is_some_and(|value| value.text == PHRASE),
        score_passed: value.is_some_and(|value| {
            value.confidence.is_finite() && minimum.is_finite() && value.confidence >= minimum
        }),
    }
}

#[cfg(test)]
#[test]
fn start_assessment_requires_both_exact_phrase_and_finite_passing_score() {
    let outcome = |text: &str, confidence| {
        Some(StartRecognition {
            text: text.to_owned(),
            confidence,
        })
    };
    assert!(assess(outcome(PHRASE, 0.5), 0.5).accepted());
    let wrong_phrase = assess(outcome("start", 1.0), 0.5);
    assert!(!wrong_phrase.exact && wrong_phrase.score_passed && !wrong_phrase.accepted());
    let low_score = assess(outcome(PHRASE, 0.1), 0.5);
    assert!(low_score.exact && !low_score.score_passed && !low_score.accepted());
    assert!(!assess(outcome(PHRASE, f32::INFINITY), 0.5).accepted());
    assert!(!assess(outcome(PHRASE, 0.5), f32::NAN).accepted());
    let no_result = assess(None, 0.5);
    assert!(!no_result.accepted());
    #[cfg(windows)]
    assert!(wrong_phrase.has_result && low_score.has_result && !no_result.has_result);
}

pub(super) struct StartRecognition {
    text: String,
    confidence: f32,
}

pub(super) async fn recognize(
    backend: &dyn RecognizerBackend,
    epoch: u64,
    pcm_24k: &[i16],
) -> Option<StartRecognition> {
    let samples = kiki_speech::resampler::resample_24k_to_16k(pcm_24k);
    let mut vad = kiki_speech::vad::VadState::new(4.0, 3);
    if !samples
        .chunks(320)
        .any(|chunk| !vad.process(chunk).is_silence)
    {
        return None;
    }

    let session = backend
        .start_session(SessionConfig {
            grammar_id: RecipientClass::Jester,
            session_id: format!("local-start-{epoch}"),
            grammar_json: GRAMMAR.to_owned(),
        })
        .await
        .ok()?;
    let audio = AudioChunk {
        samples,
        timestamp_ms: 0,
    };
    let accepted_audio = backend.push_audio(&session, &audio).is_ok();
    match backend.end_session(session).await.ok()? {
        RecognitionOutcome::Intent {
            raw_text,
            confidence,
            ..
        } if accepted_audio => Some(StartRecognition {
            text: raw_text,
            confidence,
        }),
        _ => None,
    }
}

#[cfg(all(test, windows, feature = "vosk-recognition"))]
mod tests {
    use super::*;

    #[tokio::test]
    #[ignore = "set KIKI_TEST_LOCAL_START_WAV to a 24 kHz mono PCM fixture"]
    async fn designated_vosk_model_recognizes_local_start_wav() {
        let workspace = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let fixture = std::path::PathBuf::from(
            std::env::var_os("KIKI_TEST_LOCAL_START_WAV").expect("provide offline fixture WAV"),
        );
        let missing_env = tempfile::tempdir().unwrap().path().join("settings.env");
        let model = kiki_speech::resolve_model_path(&workspace, &missing_env);
        let backend = kiki_speech::worker::VoskInProcess::new(model.clone());
        let minimum = crate::settings::resolve_speech_confidence_threshold(
            &crate::settings::Settings::default(),
        );

        let wav = std::fs::read(&fixture).unwrap();
        assert_eq!(&wav[..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        let mut remaining = &wav[12..];
        let mut pcm = None;
        let mut valid_format = false;
        while remaining.len() >= 8 {
            let len = u32::from_le_bytes(remaining[4..8].try_into().unwrap()) as usize;
            let data = &remaining[8..8 + len];
            match &remaining[..4] {
                b"fmt " => {
                    let format = u16::from_le_bytes(data[..2].try_into().unwrap());
                    let channels = u16::from_le_bytes(data[2..4].try_into().unwrap());
                    let rate = u32::from_le_bytes(data[4..8].try_into().unwrap());
                    let bits = u16::from_le_bytes(data[14..16].try_into().unwrap());
                    assert_eq!((format, channels, rate, bits), (1, 1, 24_000, 16));
                    valid_format = true;
                }
                b"data" => {
                    let (samples, remainder) = data.as_chunks::<2>();
                    assert!(remainder.is_empty());
                    pcm = Some(
                        samples
                            .iter()
                            .copied()
                            .map(i16::from_le_bytes)
                            .collect::<Vec<_>>(),
                    );
                    break;
                }
                _ => {}
            }
            remaining = &remaining[8 + len + len % 2..];
        }
        assert!(valid_format);
        let recognition = recognize(&backend, 1, &pcm.expect("PCM data")).await;
        let assessment = assess(recognition, minimum);
        eprintln!(
            "offline_start exact={} score_passed={} accepted={}",
            assessment.exact,
            assessment.score_passed,
            assessment.accepted()
        );
        assert!(assessment.accepted());
    }
}
