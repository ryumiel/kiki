#[cfg(feature = "vosk-recognition")]
mod vosk_integration {
    use std::env;
    use std::path::Path;
    use std::sync::Arc;

    use log::info;
    use tokio::sync::mpsc;

    use crate::core::intents::catalog::IntentCatalog;
    use crate::core::speech::grammar::GrammarManager;
    use crate::core::speech::orchestrator::{RecognitionOrchestrator, RecognitionResult};
    use crate::core::speech::worker::VoskInProcess;
    use crate::core::speech::RecipientClass;

    // WAV fixture generation (recommended for better recognition fidelity than synthetic tones):
    //   espeak -v en-us -s 140 "request takeoff" --stdout | sox -t wav - -r 24000 -c 1 -b 16 fixtures/request_takeoff_24k.wav
    //   sox -n -r 24000 -c 1 -b 16 fixtures/silence_2s_24k.wav trim 0.0 2.0
    // Keep fixture WAV files out of git; generate locally as needed.

    fn maybe_model_path() -> Option<String> {
        match env::var("VOSK_MODEL_PATH") {
            Ok(path) if !path.trim().is_empty() => Some(path),
            _ => {
                info!(
                    "Skipping vosk integration test: set VOSK_MODEL_PATH and run with --features vosk-recognition"
                );
                None
            }
        }
    }

    fn make_sine_wave_24k(seconds: f32, hz: f32, amplitude: i16) -> Vec<i16> {
        let sample_rate = 24_000.0_f32;
        let total_samples = (seconds * sample_rate) as usize;
        let two_pi_f = std::f32::consts::PI * 2.0;

        (0..total_samples)
            .map(|i| {
                let t = i as f32 / sample_rate;
                (amplitude as f32 * (two_pi_f * hz * t).sin()) as i16
            })
            .collect()
    }

    #[test]
    #[ignore = "Requires VOSK_MODEL_PATH and vosk-recognition feature for real Vosk pipeline"]
    fn vosk_integration_atc_phrase() {
        let Some(model_path) = maybe_model_path() else {
            return;
        };

        let catalog = Arc::new(
            IntentCatalog::load(Path::new("intent_definitions"))
                .expect("intent catalog should load"),
        );
        let grammar_manager = GrammarManager::from_catalog(catalog.as_ref());
        let backend = Box::new(VoskInProcess::new(model_path));
        let (fallback_tx, _fallback_rx) = mpsc::channel(8);

        let mut orchestrator = RecognitionOrchestrator::new(catalog, backend, fallback_tx);
        orchestrator
            .on_ptt_start(
                RecipientClass::ATC,
                grammar_manager
                    .get_grammar_json(RecipientClass::ATC)
                    .to_string(),
            )
            .expect("PTT start should succeed");

        let pseudo_speech = make_sine_wave_24k(1.4, 440.0, 2_000);
        orchestrator.on_audio_chunk_24k(&pseudo_speech);

        let result = orchestrator.on_ptt_release();
        assert!(
            matches!(
                result,
                RecognitionResult::Dispatched(_) | RecognitionResult::Fallback
            ),
            "expected dispatch or fallback from full pipeline, got: {:?}",
            result
        );
    }

    #[test]
    #[ignore = "Requires VOSK_MODEL_PATH and vosk-recognition feature for real Vosk pipeline"]
    fn vosk_integration_silence() {
        let Some(model_path) = maybe_model_path() else {
            return;
        };

        let catalog = Arc::new(
            IntentCatalog::load(Path::new("intent_definitions"))
                .expect("intent catalog should load"),
        );
        let grammar_manager = GrammarManager::from_catalog(catalog.as_ref());
        let backend = Box::new(VoskInProcess::new(model_path));
        let (fallback_tx, _fallback_rx) = mpsc::channel(8);

        let mut orchestrator = RecognitionOrchestrator::new(catalog, backend, fallback_tx);
        orchestrator
            .on_ptt_start(
                RecipientClass::ATC,
                grammar_manager
                    .get_grammar_json(RecipientClass::ATC)
                    .to_string(),
            )
            .expect("PTT start should succeed");

        let silence = vec![0_i16; 48_000];
        orchestrator.on_audio_chunk_24k(&silence);

        let result = orchestrator.on_ptt_release();
        assert_eq!(
            result,
            RecognitionResult::Fallback,
            "silence should map to Unknown/[unk] and trigger fallback"
        );
    }
}
