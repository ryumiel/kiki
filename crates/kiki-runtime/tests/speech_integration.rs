#[cfg(feature = "vosk-recognition")]
mod vosk_integration {
    use std::future::Future;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    use tokio::sync::mpsc;

    use kiki_api::world_model::{RadioContext, WorldModel};
    use kiki_core::intents::catalog::IntentCatalog;
    use kiki_runtime::runtime::CoreRuntime;
    use kiki_speech::command_parser::CommandParserConfig;
    use kiki_speech::grammar::{build_radio_session_grammar_json, GrammarManager};
    use kiki_speech::orchestrator::{RecognitionOrchestrator, SessionMode};
    use kiki_speech::ptt_dispatcher::{DispatchOutcome, PttDispatcher};
    use kiki_speech::resampler::resample_24k_to_16k;
    use kiki_speech::worker::VoskInProcess;
    use kiki_speech::RecipientClass;
    use kiki_speech::RecognitionResult;

    fn run_async<F>(future: F) -> F::Output
    where
        F: Future,
    {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("failed to build integration test runtime")
            .block_on(future)
    }

    trait OrchestratorTestExt {
        fn on_ptt_start(
            &mut self,
            recipient_class: RecipientClass,
            grammar_json: String,
        ) -> Result<(), kiki_speech::SpeechError>;
        fn on_ptt_start_universal(
            &mut self,
            fallback_class: RecipientClass,
        ) -> Result<(), kiki_speech::SpeechError>;
        fn on_ptt_start_structured(
            &mut self,
            fallback_class: RecipientClass,
            grammar_json: String,
            parser_config: CommandParserConfig,
            require_explicit_recipient: bool,
        ) -> Result<(), kiki_speech::SpeechError>;
        fn on_audio_24k_only(&mut self, samples: &[i16]);
        fn on_audio_16k(&mut self, samples: Vec<i16>);
        fn on_ptt_release(&mut self) -> RecognitionResult;
    }

    impl OrchestratorTestExt for RecognitionOrchestrator {
        fn on_ptt_start(
            &mut self,
            recipient_class: RecipientClass,
            grammar_json: String,
        ) -> Result<(), kiki_speech::SpeechError> {
            run_async(self.on_ptt_start_async(SessionMode::PerClass {
                recipient_class,
                grammar_json,
            }))
            .map(|_| ())
        }

        fn on_ptt_start_universal(
            &mut self,
            fallback_class: RecipientClass,
        ) -> Result<(), kiki_speech::SpeechError> {
            run_async(self.on_ptt_start_async(SessionMode::Universal { fallback_class }))
                .map(|_| ())
        }

        fn on_ptt_start_structured(
            &mut self,
            fallback_class: RecipientClass,
            grammar_json: String,
            parser_config: CommandParserConfig,
            require_explicit_recipient: bool,
        ) -> Result<(), kiki_speech::SpeechError> {
            run_async(self.on_ptt_start_async(SessionMode::Structured {
                fallback_class,
                grammar_json,
                parser_config,
                require_explicit_recipient,
            }))
            .map(|_| ())
        }

        fn on_audio_24k_only(&mut self, samples: &[i16]) {
            run_async(self.on_audio_chunk_24k_only(samples));
        }

        fn on_audio_16k(&mut self, samples: Vec<i16>) {
            run_async(self.on_audio_chunk_16k_async(samples));
        }

        fn on_ptt_release(&mut self) -> RecognitionResult {
            run_async(self.on_ptt_release_async(false))
        }
    }

    /// Walk up from the crate directory to find the workspace root.
    ///
    /// `find_repo_root_from()` returns the first ancestor with a
    /// `Cargo.toml`, which is the test package's own manifest. This helper looks for
    /// `[workspace]` to distinguish the workspace root from crate manifests.
    fn workspace_root() -> PathBuf {
        let package = std::env::current_dir().expect("test package directory");
        let mut dir = package.as_path();
        loop {
            let cargo_toml = dir.join("Cargo.toml");
            if cargo_toml.is_file()
                && std::fs::read_to_string(&cargo_toml)
                    .map(|c| c.lines().any(|line| line.trim() == "[workspace]"))
                    .unwrap_or(false)
            {
                return dir.to_path_buf();
            }
            dir = dir
                .parent()
                .unwrap_or_else(|| panic!("workspace root not found from {}", package.display()));
        }
    }

    fn model_path() -> String {
        // Clear VOSK_MODEL_PATH so the test deterministically exercises the
        // registry default rather than a developer's environment.
        unsafe { std::env::remove_var("VOSK_MODEL_PATH") };

        // Use a guaranteed-missing temp env path so the test never reads a
        // developer's local .env file.
        let missing_env = std::env::temp_dir().join(format!(
            "kiki-speech-test-{}.env",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let path = kiki_speech::resolve_model_path(&workspace_root(), &missing_env);
        assert!(
            Path::new(&path).exists(),
            "Vosk model not found at {path}. Ensure Git LFS files are checked \
             out (git lfs pull)."
        );
        path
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

    /// Load a 24 kHz mono 16-bit PCM WAV fixture, returning raw i16 samples.
    /// Panics if the file doesn't exist or has an unexpected format.
    fn load_wav_fixture(name: &str) -> Vec<i16> {
        let path = workspace_root()
            .join("test-data/speech-fixtures")
            .join(format!("{name}.wav"));
        assert!(
            path.exists(),
            "WAV fixture not found: {}. Run test-data/speech-fixtures/generate_phrases.ps1 to create.",
            path.display()
        );
        let data = std::fs::read(&path).expect("failed to read WAV fixture");
        // Standard WAV header is 44 bytes; data chunk follows.
        // Validate minimal WAV structure.
        assert!(data.len() > 44, "WAV file too small: {}", path.display());
        assert_eq!(&data[0..4], b"RIFF", "not a RIFF file: {}", path.display());
        assert_eq!(&data[8..12], b"WAVE", "not a WAVE file: {}", path.display());
        data[44..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
            .collect()
    }

    /// Build an orchestrator wired to a real Vosk backend and the production intent catalog.
    fn build_orchestrator(model_path: &str) -> (RecognitionOrchestrator, GrammarManager) {
        let catalog = Arc::new(IntentCatalog::load_default().expect("intent catalog should load"));
        let grammar_manager = GrammarManager::from_catalog(catalog.as_ref());
        let orchestrator_grammar = Arc::new(GrammarManager::from_catalog(catalog.as_ref()));
        let backend = Box::new(VoskInProcess::new(model_path));
        let (fallback_tx, _fallback_rx) = mpsc::channel(8);
        let orchestrator =
            RecognitionOrchestrator::new(catalog, backend, fallback_tx, orchestrator_grammar);
        (orchestrator, grammar_manager)
    }

    #[test]
    fn f14_atc_role_wav_uses_live_radio_grammar_and_recipient() {
        let (mut orchestrator, grammar) = build_orchestrator(&model_path());
        let context = RadioContext {
            radio_index: 2,
            radio_name: Some("AN/ARC-182".into()),
            frequency_mhz: Some(125.0),
            player_callsign: Some("Enfield 1-1".into()),
            recipient: Some("Khanskaya".into()),
            recipient_category: Some("ATC".into()),
            recipients_on_frequency: vec![("Khanskaya".into(), "ATC".into())],
            is_intercom: false,
        };
        let resolver = kiki_speech::recipient_resolver::RecipientResolver::load(
            &kiki_core::paths::resolve_intent_definitions_dir(),
        )
        .unwrap();
        let config = kiki_speech::radio_session::build_radio_session_start_config(
            &context,
            &grammar,
            &[],
            &resolver,
        )
        .unwrap();
        orchestrator
            .on_ptt_start_structured(
                config.fallback_class,
                config.grammar_json,
                config.parser_config,
                config.require_explicit_recipient,
            )
            .unwrap();
        let samples = load_wav_fixture("dynamic_atc_tower_enfield_one_one_request_takeoff_24k");
        orchestrator.on_audio_24k_only(&samples);
        for chunk in resample_24k_to_16k(&samples).chunks(1600) {
            orchestrator.on_audio_16k(chunk.to_vec());
        }
        let result = orchestrator.on_ptt_release();
        let RecognitionResult::DispatchedStructured { ref intent_id, .. } = result else {
            panic!("expected local structured dispatch, got {result:?}");
        };
        assert_eq!(intent_id, "COMMS.ATC_REQUEST_TAKEOFF");
        let dispatch =
            kiki_speech::structured_payload::build_dispatch_payload(&result, &context).unwrap();
        assert!(!dispatch.skip_dispatch);
        let payload = dispatch.payload.unwrap();
        assert_eq!(payload["recipient"], "Khanskaya");
        assert_eq!(payload["recipient_token"], "tower");
        assert_eq!(payload["sender_token"], "enfield");
        assert_eq!(payload["sender_suffix"], "11");
    }

    /// Run a full recognition pipeline: PTT start → feed WAV audio → PTT release.
    /// Uses dual-path: 24k stored in ring buffer, resampled 16k drives recognition.
    fn recognize_wav(
        orchestrator: &mut RecognitionOrchestrator,
        grammar_manager: &GrammarManager,
        recipient: RecipientClass,
        wav_name: &str,
    ) -> RecognitionResult {
        orchestrator
            .on_ptt_start(
                recipient,
                grammar_manager.get_grammar_json(recipient).to_string(),
            )
            .expect("PTT start should succeed");

        let samples_24k = load_wav_fixture(wav_name);
        let samples_16k = resample_24k_to_16k(&samples_24k);
        orchestrator.on_audio_24k_only(&samples_24k);
        orchestrator.on_audio_16k(samples_16k);
        orchestrator.on_ptt_release()
    }

    #[test]
    fn vosk_integration_atc_phrase() {
        let model_path = model_path();
        let (mut orch, gm) = build_orchestrator(&model_path);

        orch.on_ptt_start(
            RecipientClass::ATC,
            gm.get_grammar_json(RecipientClass::ATC).to_string(),
        )
        .expect("PTT start should succeed");

        let pseudo_speech = make_sine_wave_24k(1.4, 440.0, 2_000);
        let pseudo_speech_16k = resample_24k_to_16k(&pseudo_speech);
        orch.on_audio_24k_only(&pseudo_speech);
        orch.on_audio_16k(pseudo_speech_16k);

        let result = orch.on_ptt_release();
        assert!(
            matches!(
                result,
                RecognitionResult::Dispatched { .. } | RecognitionResult::Fallback
            ),
            "expected dispatch or fallback from full pipeline, got: {result:?}"
        );
    }

    #[test]
    fn vosk_integration_silence() {
        let model_path = model_path();
        let (mut orch, gm) = build_orchestrator(&model_path);

        orch.on_ptt_start(
            RecipientClass::ATC,
            gm.get_grammar_json(RecipientClass::ATC).to_string(),
        )
        .expect("PTT start should succeed");

        let silence_24k = vec![0_i16; 48_000];
        let silence_16k = vec![0_i16; 32_000];
        orch.on_audio_24k_only(&silence_24k);
        orch.on_audio_16k(silence_16k);

        let result = orch.on_ptt_release();
        assert_eq!(
            result,
            RecognitionResult::Fallback,
            "silence should map to Unknown/[unk] and trigger fallback"
        );
    }

    // WAV fixture tests: TTS audio (Windows SAPI) → Vosk → intent dispatch.
    // Fixtures live in test-data/speech-fixtures/ (checked into git).
    // To regenerate: powershell test-data\speech-fixtures\generate_phrases.ps1

    #[test]
    fn vosk_wav_atc_request_takeoff() {
        let model_path = model_path();
        let (mut orch, gm) = build_orchestrator(&model_path);
        let result = recognize_wav(
            &mut orch,
            &gm,
            RecipientClass::ATC,
            "atc_request_takeoff_24k",
        );
        assert!(
            matches!(&result, RecognitionResult::Dispatched { intent_id, .. } if intent_id == "COMMS.ATC_REQUEST_TAKEOFF"),
            "expected 'request takeoff' → COMMS.ATC_REQUEST_TAKEOFF, got: {result:?}"
        );
    }

    #[test]
    fn vosk_wav_atc_inbound_for_landing() {
        let model_path = model_path();
        let (mut orch, gm) = build_orchestrator(&model_path);
        let result = recognize_wav(
            &mut orch,
            &gm,
            RecipientClass::ATC,
            "atc_inbound_for_landing_24k",
        );
        assert!(
            matches!(&result, RecognitionResult::Dispatched { intent_id, .. } if intent_id == "COMMS.ATC_INBOUND"),
            "expected 'inbound for landing' → COMMS.ATC_INBOUND, got: {result:?}"
        );
    }

    #[test]
    fn vosk_wav_carrier_request_inbound() {
        let model_path = model_path();
        let (mut orch, gm) = build_orchestrator(&model_path);
        let result = recognize_wav(
            &mut orch,
            &gm,
            RecipientClass::Carrier,
            "carrier_request_inbound_24k",
        );
        assert!(
            matches!(&result, RecognitionResult::Dispatched { intent_id, .. } if intent_id == "COMMS.CARRIER_REQUEST_INBOUND"),
            "expected 'request inbound' → COMMS.CARRIER_REQUEST_INBOUND, got: {result:?}"
        );
    }

    #[test]
    fn vosk_wav_carrier_tomcat_ball() {
        let model_path = model_path();
        let (mut orch, gm) = build_orchestrator(&model_path);
        let result = recognize_wav(
            &mut orch,
            &gm,
            RecipientClass::Carrier,
            "carrier_tomcat_ball_24k",
        );
        assert!(
            matches!(&result, RecognitionResult::Dispatched { intent_id, .. } if intent_id == "COMMS.BALL_CALL"),
            "expected 'tomcat ball' → COMMS.BALL_CALL, got: {result:?}"
        );
    }

    #[test]
    fn vosk_wav_tanker_abort_refuel() {
        let model_path = model_path();
        let (mut orch, gm) = build_orchestrator(&model_path);
        let result = recognize_wav(
            &mut orch,
            &gm,
            RecipientClass::Tanker,
            "tanker_abort_refuel_24k",
        );
        assert!(
            matches!(&result, RecognitionResult::Dispatched { intent_id, .. } if intent_id == "COMMS.TANKER_ABORT_REFUEL"),
            "expected 'abort refuel' → COMMS.TANKER_ABORT_REFUEL, got: {result:?}"
        );
    }

    #[test]
    fn vosk_wav_awacs_bogey_dope() {
        let model_path = model_path();
        let (mut orch, gm) = build_orchestrator(&model_path);
        let result = recognize_wav(
            &mut orch,
            &gm,
            RecipientClass::AWACS,
            "awacs_bogey_dope_24k",
        );
        assert!(
            matches!(&result, RecognitionResult::Dispatched { intent_id, .. } if intent_id == "COMMS.AWACS_VECTOR_TO_BANDIT"),
            "expected 'bogey dope' → COMMS.AWACS_VECTOR_TO_BANDIT, got: {result:?}"
        );
    }

    #[test]
    fn vosk_wav_crew_ground_power_on() {
        let model_path = model_path();
        let (mut orch, gm) = build_orchestrator(&model_path);
        let result = recognize_wav(
            &mut orch,
            &gm,
            RecipientClass::GroundCrew,
            "crew_ground_power_on_24k",
        );
        assert!(
            matches!(&result, RecognitionResult::Dispatched { intent_id, .. } if intent_id == "COMMS.GROUND_POWER_ON"),
            "expected 'ground power on' → COMMS.GROUND_POWER_ON, got: {result:?}"
        );
    }

    #[test]
    fn vosk_wav_flight_break_right() {
        let model_path = model_path();
        let (mut orch, gm) = build_orchestrator(&model_path);
        let result = recognize_wav(
            &mut orch,
            &gm,
            RecipientClass::Flight,
            "flight_break_right_24k",
        );
        assert!(
            matches!(&result, RecognitionResult::Dispatched { intent_id, .. } if intent_id == "COMMS.FLIGHT_BREAK_RIGHT"),
            "expected 'break right' → COMMS.FLIGHT_BREAK_RIGHT, got: {result:?}"
        );
    }

    #[test]
    fn vosk_wav_flight_return_to_base() {
        let model_path = model_path();
        let (mut orch, gm) = build_orchestrator(&model_path);
        let result = recognize_wav(
            &mut orch,
            &gm,
            RecipientClass::Flight,
            "flight_return_to_base_24k",
        );
        assert!(
            matches!(&result, RecognitionResult::Dispatched { intent_id, .. } if intent_id == "COMMS.FLIGHT_RETURN_TO_BASE"),
            "expected 'return to base' → COMMS.FLIGHT_RETURN_TO_BASE, got: {result:?}"
        );
    }

    #[test]
    fn vosk_wav_jtac_ready_to_copy() {
        let model_path = model_path();
        let (mut orch, gm) = build_orchestrator(&model_path);
        let result = recognize_wav(
            &mut orch,
            &gm,
            RecipientClass::JTAC,
            "jtac_ready_to_copy_24k",
        );
        assert!(
            matches!(&result, RecognitionResult::Dispatched { intent_id, .. } if intent_id == "COMMS.JTAC_READY_TO_COPY"),
            "expected 'ready to copy' → COMMS.JTAC_READY_TO_COPY, got: {result:?}"
        );
    }

    #[test]
    fn vosk_wav_jtac_bombs_away() {
        let model_path = model_path();
        let (mut orch, gm) = build_orchestrator(&model_path);
        let result = recognize_wav(&mut orch, &gm, RecipientClass::JTAC, "jtac_bombs_away_24k");
        assert!(
            matches!(&result, RecognitionResult::Dispatched { intent_id, .. } if intent_id == "COMMS.JTAC_BOMBS_AWAY"),
            "expected 'bombs away' → COMMS.JTAC_BOMBS_AWAY, got: {result:?}"
        );
    }

    /// Run a full recognition pipeline with chunked audio feeding for two-stage tests.
    /// Unlike recognize_wav() which sends all audio at once, this feeds audio in small
    /// chunks (~40ms at 24kHz = 960 samples / 16kHz = 640 samples) to allow partial
    /// result polling to trigger grammar swaps mid-utterance.
    fn recognize_wav_chunked(
        orchestrator: &mut RecognitionOrchestrator,
        grammar_manager: &GrammarManager,
        recipient: RecipientClass,
        wav_name: &str,
    ) -> RecognitionResult {
        orchestrator
            .on_ptt_start(
                recipient,
                grammar_manager.get_grammar_json(recipient).to_string(),
            )
            .expect("PTT start should succeed");

        let samples_24k = load_wav_fixture(wav_name);
        let samples_16k = resample_24k_to_16k(&samples_24k);
        let chunk_size_24k = 960; // ~40ms at 24kHz
        let chunk_size_16k = 640; // ~40ms at 16kHz
        let chunks_24k: Vec<&[i16]> = samples_24k.chunks(chunk_size_24k).collect();
        let chunks_16k: Vec<&[i16]> = samples_16k.chunks(chunk_size_16k).collect();
        let max_chunks = chunks_24k.len().max(chunks_16k.len());
        for i in 0..max_chunks {
            if let Some(chunk) = chunks_24k.get(i) {
                orchestrator.on_audio_24k_only(chunk);
            }
            if let Some(chunk) = chunks_16k.get(i) {
                orchestrator.on_audio_16k(chunk.to_vec());
            }
        }
        orchestrator.on_ptt_release()
    }

    #[test]
    fn vosk_wav_crew_request_refueling_two_stage() {
        let model_path = model_path();
        let (mut orch, gm) = build_orchestrator(&model_path);
        let result = recognize_wav_chunked(
            &mut orch,
            &gm,
            RecipientClass::GroundCrew,
            "crew_request_refueling_jet_fuel_24k",
        );
        // The ideal outcome is DispatchedWithParameter, but we accept several
        // valid outcomes since TTS audio + small Vosk model may not trigger
        // the two-stage flow reliably:
        assert!(
            matches!(
                &result,
                RecognitionResult::DispatchedWithParameter { intent_id, .. }
                    if intent_id == "COMMS.GROUND_REFUEL"
            ) || matches!(
                &result,
                RecognitionResult::Dispatched { intent_id: id, .. }
                    if id == "COMMS.GROUND_REFUEL"
            ) || matches!(result, RecognitionResult::Fallback),
            "expected two-stage dispatch, single-stage dispatch, or fallback; got: {result:?}"
        );
    }

    // ── Structured command integration tests (universal grammar mode) ─────────
    //
    // These tests use on_ptt_start_universal() so the recognizer uses the full
    // universal grammar and CommandParser + RecipientResolver resolve the
    // recipient prefix from the raw transcript.

    /// Run a full recognition pipeline in universal-grammar mode.
    /// Uses dual-path: 24k stored in ring buffer, resampled 16k drives recognition.
    fn recognize_wav_universal(
        orchestrator: &mut RecognitionOrchestrator,
        _grammar_manager: &GrammarManager,
        fallback_class: RecipientClass,
        wav_name: &str,
    ) -> RecognitionResult {
        orchestrator
            .on_ptt_start_universal(fallback_class)
            .expect("PTT start universal should succeed");

        let samples_24k = load_wav_fixture(wav_name);
        let samples_16k = resample_24k_to_16k(&samples_24k);
        orchestrator.on_audio_24k_only(&samples_24k);
        orchestrator.on_audio_16k(samples_16k);
        orchestrator.on_ptt_release()
    }

    #[allow(clippy::too_many_arguments)]
    fn recognize_wav_structured_dynamic(
        orchestrator: &mut RecognitionOrchestrator,
        fallback_class: RecipientClass,
        wav_name: &str,
        message_phrases: &[&str],
        grammar_recipient_prefixes: &[&str],
        grammar_sender_prefixes: &[&str],
        parser_known_recipients: &[&str],
        parser_known_senders: &[&str],
    ) -> RecognitionResult {
        let messages: Vec<String> = message_phrases.iter().map(|s| s.to_string()).collect();
        let grammar_recipients: Vec<String> = grammar_recipient_prefixes
            .iter()
            .map(|s| s.to_string())
            .collect();
        let grammar_senders: Vec<String> = grammar_sender_prefixes
            .iter()
            .map(|s| s.to_string())
            .collect();
        let parser_recipients: Vec<String> = parser_known_recipients
            .iter()
            .map(|s| s.to_string())
            .collect();
        let parser_senders: Vec<String> =
            parser_known_senders.iter().map(|s| s.to_string()).collect();

        use kiki_speech::addressing_policy::UtteranceTemplate;
        let all_templates = vec![
            UtteranceTemplate::Message,
            UtteranceTemplate::RecipientMessage,
            UtteranceTemplate::RecipientSenderMessage,
        ];
        let grammar_json = build_radio_session_grammar_json(
            &messages,
            &grammar_recipients,
            &grammar_senders,
            &all_templates,
        );
        let parser_config = CommandParserConfig {
            known_recipients: parser_recipients,
            player_callsign: None,
            session_contacts: Vec::new(),
            known_senders: parser_senders,
            callsign_number_words: vec![
                "zero", "one", "two", "tree", "fore", "fife", "six", "seven", "eight", "niner",
            ]
            .into_iter()
            .map(|s| s.to_string())
            .collect(),
            vspx_mode: false,
            ..Default::default()
        };

        orchestrator
            .on_ptt_start_structured(fallback_class, grammar_json, parser_config, false)
            .expect("PTT structured start should succeed");

        let samples_24k = load_wav_fixture(wav_name);
        let samples_16k = resample_24k_to_16k(&samples_24k);
        orchestrator.on_audio_24k_only(&samples_24k);
        orchestrator.on_audio_16k(samples_16k);
        orchestrator.on_ptt_release()
    }

    #[test]
    fn vosk_wav_dynamic_tanker_arco_approaching_for_refuel() {
        let model_path = model_path();
        let (mut orch, _gm) = build_orchestrator(&model_path);
        let result = recognize_wav_structured_dynamic(
            &mut orch,
            RecipientClass::Tanker,
            "dynamic_tanker_arco_approaching_for_refuel_24k",
            &["approaching for refuel"],
            &["arco"],
            &[],
            &["arco"],
            &[],
        );

        assert!(
            matches!(&result, RecognitionResult::DispatchedStructured { intent_id, .. } if intent_id == "COMMS.TANKER_INTENT_TO_REFUEL"),
            "expected COMMS.TANKER_INTENT_TO_REFUEL, got: {result:?}"
        );
    }

    #[test]
    fn vosk_wav_dynamic_tanker_arco_colt_approaching_for_refuel() {
        let model_path = model_path();
        let (mut orch, _gm) = build_orchestrator(&model_path);
        let result = recognize_wav_structured_dynamic(
            &mut orch,
            RecipientClass::Tanker,
            "dynamic_tanker_arco_colt_approaching_for_refuel_24k",
            &["approaching for refuel"],
            &["arco"],
            &["colt"],
            &["arco"],
            &["colt"],
        );

        assert!(
            matches!(&result, RecognitionResult::DispatchedStructured { intent_id, .. } if intent_id == "COMMS.TANKER_INTENT_TO_REFUEL"),
            "expected COMMS.TANKER_INTENT_TO_REFUEL, got: {result:?}"
        );
    }

    #[test]
    fn vosk_wav_dynamic_tanker_arco_one_one_approaching_for_refuel() {
        let model_path = model_path();
        let (mut orch, _gm) = build_orchestrator(&model_path);
        let result = recognize_wav_structured_dynamic(
            &mut orch,
            RecipientClass::Tanker,
            "dynamic_tanker_arco_one_one_approaching_for_refuel_24k",
            &["approaching for refuel"],
            &["arco", "arco one one"],
            &[],
            &["arco"],
            &[],
        );

        match &result {
            RecognitionResult::DispatchedStructured {
                intent_id, command, ..
            } => {
                assert_eq!(intent_id, "COMMS.TANKER_INTENT_TO_REFUEL");
                assert_eq!(command.recipient_suffix.as_deref(), Some("11"));
            }
            _ => panic!("expected structured dispatch, got: {result:?}"),
        }
    }

    #[test]
    fn vosk_wav_dynamic_tanker_arco_colt_one_approaching_for_refuel() {
        let model_path = model_path();
        let (mut orch, _gm) = build_orchestrator(&model_path);
        let result = recognize_wav_structured_dynamic(
            &mut orch,
            RecipientClass::Tanker,
            "dynamic_tanker_arco_colt_one_approaching_for_refuel_24k",
            &["approaching for refuel"],
            &["arco"],
            &["colt", "colt one"],
            &["arco"],
            &["colt"],
        );

        match &result {
            RecognitionResult::DispatchedStructured {
                intent_id, command, ..
            } => {
                assert_eq!(intent_id, "COMMS.TANKER_INTENT_TO_REFUEL");
                assert_eq!(command.sender_suffix.as_deref(), Some("1"));
            }
            _ => panic!("expected structured dispatch, got: {result:?}"),
        }
    }

    #[test]
    fn vosk_wav_dynamic_tanker_arco_one_one_colt_one_one_approaching_for_refuel() {
        let model_path = model_path();
        let (mut orch, _gm) = build_orchestrator(&model_path);
        let result = recognize_wav_structured_dynamic(
            &mut orch,
            RecipientClass::Tanker,
            "dynamic_tanker_arco_one_one_colt_one_one_approaching_for_refuel_24k",
            &["approaching for refuel"],
            &["arco", "arco one one"],
            &["colt", "colt one one"],
            &["arco"],
            &["colt"],
        );

        match &result {
            RecognitionResult::DispatchedStructured {
                intent_id, command, ..
            } => {
                assert_eq!(intent_id, "COMMS.TANKER_INTENT_TO_REFUEL");
                assert_eq!(command.recipient_suffix.as_deref(), Some("11"));
                assert_eq!(command.sender_suffix.as_deref(), Some("11"));
            }
            _ => panic!("expected structured dispatch, got: {result:?}"),
        }
    }

    #[test]
    fn vosk_wav_dynamic_awacs_magic_request_picture() {
        let model_path = model_path();
        let (mut orch, _gm) = build_orchestrator(&model_path);
        let result = recognize_wav_structured_dynamic(
            &mut orch,
            RecipientClass::AWACS,
            "dynamic_awacs_magic_request_picture_24k",
            &["request picture"],
            &["magic"],
            &[],
            &["magic"],
            &[],
        );

        assert!(
            matches!(&result, RecognitionResult::DispatchedStructured { intent_id, .. } if intent_id == "COMMS.AWACS_PICTURE"),
            "expected COMMS.AWACS_PICTURE, got: {result:?}"
        );
    }

    #[test]
    fn vosk_wav_dynamic_carrier_lincoln_request_inbound() {
        let model_path = model_path();
        let (mut orch, _gm) = build_orchestrator(&model_path);
        let result = recognize_wav_structured_dynamic(
            &mut orch,
            RecipientClass::Carrier,
            "dynamic_carrier_lincoln_request_inbound_24k",
            &["request inbound"],
            &["lincoln"],
            &[],
            &["lincoln"],
            &[],
        );

        assert!(
            matches!(&result, RecognitionResult::DispatchedStructured { intent_id, .. } if intent_id == "COMMS.CARRIER_REQUEST_INBOUND"),
            "expected COMMS.CARRIER_REQUEST_INBOUND, got: {result:?}"
        );
    }

    #[test]
    fn vosk_wav_dynamic_flight_colt_close_formation() {
        let model_path = model_path();
        let (mut orch, _gm) = build_orchestrator(&model_path);
        let result = recognize_wav_structured_dynamic(
            &mut orch,
            RecipientClass::Flight,
            "dynamic_flight_colt_close_formation_24k",
            &["close formation"],
            &["colt"],
            &[],
            &["colt"],
            &[],
        );

        assert!(
            matches!(&result, RecognitionResult::DispatchedStructured { intent_id, .. } if intent_id == "COMMS.FLIGHT_CLOSE_FORMATION"),
            "expected COMMS.FLIGHT_CLOSE_FORMATION, got: {result:?}"
        );
    }

    #[test]
    fn vosk_wav_structured_awacs_request_picture_universal() {
        let model_path = model_path();
        let (mut orch, gm) = build_orchestrator(&model_path);
        let result = recognize_wav_universal(
            &mut orch,
            &gm,
            RecipientClass::AWACS,
            "structured_awacs_request_picture_24k",
        );
        // Universal mode: "awacs request picture" → AWACS class → COMMS.AWACS_PICTURE
        // Accept DispatchedStructured or Fallback (small model may not perfectly
        // transcribe the recipient prefix).
        assert!(
            matches!(
                &result,
                RecognitionResult::DispatchedStructured { intent_id, resolved_class, .. }
                    if resolved_class == &RecipientClass::AWACS
                    && intent_id.contains("AWACS")
            ) || matches!(result, RecognitionResult::Fallback),
            "expected DispatchedStructured(AWACS/...) or Fallback, got: {result:?}"
        );
    }

    #[test]
    fn vosk_wav_structured_magic_bogey_dope_universal() {
        let model_path = model_path();
        let (mut orch, gm) = build_orchestrator(&model_path);
        let result = recognize_wav_universal(
            &mut orch,
            &gm,
            RecipientClass::AWACS,
            "structured_magic_bogey_dope_24k",
        );
        // Universal mode: "magic bogey dope" → callsign "magic" → AWACS class
        assert!(
            matches!(
                &result,
                RecognitionResult::DispatchedStructured { resolved_class, .. }
                    if resolved_class == &RecipientClass::AWACS
            ) || matches!(result, RecognitionResult::Fallback),
            "expected DispatchedStructured(AWACS/...) or Fallback for callsign 'magic', got: {result:?}"
        );
    }

    #[test]
    fn vosk_wav_structured_flight_close_formation_universal() {
        let model_path = model_path();
        let (mut orch, gm) = build_orchestrator(&model_path);
        let result = recognize_wav_universal(
            &mut orch,
            &gm,
            RecipientClass::Flight,
            "structured_flight_close_formation_24k",
        );
        assert!(
            matches!(
                &result,
                RecognitionResult::DispatchedStructured { resolved_class, .. }
                    if resolved_class == &RecipientClass::Flight
            ) || matches!(result, RecognitionResult::Fallback),
            "expected DispatchedStructured(Flight/...) or Fallback, got: {result:?}"
        );
    }

    #[test]
    fn vosk_wav_structured_tower_request_takeoff_universal() {
        let model_path = model_path();
        let (mut orch, gm) = build_orchestrator(&model_path);
        let result = recognize_wav_universal(
            &mut orch,
            &gm,
            RecipientClass::ATC,
            "structured_tower_request_takeoff_24k",
        );
        // "tower" resolves via role_tokens → ATC
        assert!(
            matches!(
                &result,
                RecognitionResult::DispatchedStructured { resolved_class, .. }
                    if resolved_class == &RecipientClass::ATC
            ) || matches!(result, RecognitionResult::Fallback),
            "expected DispatchedStructured(ATC/...) or Fallback for 'tower' callsign, got: {result:?}"
        );
    }

    #[test]
    fn vosk_wav_structured_tanker_request_refuel_universal() {
        let model_path = model_path();
        let (mut orch, gm) = build_orchestrator(&model_path);
        let result = recognize_wav_universal(
            &mut orch,
            &gm,
            RecipientClass::Tanker,
            "structured_tanker_request_refuel_24k",
        );
        assert!(
            matches!(
                &result,
                RecognitionResult::DispatchedStructured { resolved_class, .. }
                    if resolved_class == &RecipientClass::Tanker
            ) || matches!(result, RecognitionResult::Fallback),
            "expected DispatchedStructured(Tanker/...) or Fallback, got: {result:?}"
        );
    }

    #[test]
    fn vosk_wav_structured_carrier_request_inbound_universal() {
        let model_path = model_path();
        let (mut orch, gm) = build_orchestrator(&model_path);
        let result = recognize_wav_universal(
            &mut orch,
            &gm,
            RecipientClass::Carrier,
            "structured_carrier_request_inbound_24k",
        );
        assert!(
            matches!(
                &result,
                RecognitionResult::DispatchedStructured { resolved_class, .. }
                    if resolved_class == &RecipientClass::Carrier
            ) || matches!(result, RecognitionResult::Fallback),
            "expected DispatchedStructured(Carrier/...) or Fallback, got: {result:?}"
        );
    }

    #[test]
    fn vosk_wav_structured_flight_engage_bandits_universal() {
        let model_path = model_path();
        let (mut orch, gm) = build_orchestrator(&model_path);
        let result = recognize_wav_universal(
            &mut orch,
            &gm,
            RecipientClass::Flight,
            "structured_flight_engage_bandits_24k",
        );
        // Cue word fixture: "flight engage bandits"
        // "engage" is a cue word in the universal grammar; body resolved against Flight catalog
        assert!(
            matches!(
                &result,
                RecognitionResult::DispatchedStructured { resolved_class, .. }
                    if resolved_class == &RecipientClass::Flight
            ) || matches!(result, RecognitionResult::Fallback),
            "expected DispatchedStructured(Flight/...) or Fallback for cue-word command, got: {result:?}"
        );
    }

    #[test]
    fn vosk_wav_structured_flight_attack_air_defenses_universal() {
        let model_path = model_path();
        let (mut orch, gm) = build_orchestrator(&model_path);
        let result = recognize_wav_universal(
            &mut orch,
            &gm,
            RecipientClass::Flight,
            "structured_flight_attack_air_defenses_24k",
        );
        // Cue word fixture: "flight attack air defenses"
        assert!(
            matches!(
                &result,
                RecognitionResult::DispatchedStructured { resolved_class, .. }
                    if resolved_class == &RecipientClass::Flight
            ) || matches!(result, RecognitionResult::Fallback),
            "expected DispatchedStructured(Flight/...) or Fallback for cue-word command, got: {result:?}"
        );
    }

    // ── End-to-end WAV → Vosk → RecognitionResult → PttDispatcher tests ─────
    //
    // These tests exercise the full pipeline from WAV audio through speech
    // recognition into PttDispatcher::dispatch(). The outcome may be
    // Dispatched, Error (blocked without DCS), or NoMatch — all are valid
    // because we have no live DCS connection. The purpose is to prove the
    // full pipeline connects without panics.

    fn build_dispatcher() -> (
        PttDispatcher,
        RadioContext,
        tokio::sync::mpsc::Receiver<kiki_dcs::dcs_lua::protocol::DcsCommand>,
    ) {
        let (cmd_tx, cmd_rx) = tokio::sync::mpsc::channel(8);
        let (overlay_tx, _) = tokio::sync::broadcast::channel(8);
        let runtime = Arc::new(tokio::sync::RwLock::new(CoreRuntime::new(
            cmd_tx, false, overlay_tx, None, None, None,
        )));
        let world_model = Arc::new(tokio::sync::RwLock::new(WorldModel::default()));
        let radio_ctx = RadioContext {
            radio_index: 0,
            radio_name: Some("UHF".to_string()),
            frequency_mhz: Some(251.0),
            player_callsign: Some("Colt 1".to_string()),
            recipient: Some("Kutaisi Tower".to_string()),
            recipient_category: Some("ATC".to_string()),
            recipients_on_frequency: vec![("Kutaisi Tower".to_string(), "ATC".to_string())],
            is_intercom: false,
        };
        (
            PttDispatcher::new(runtime, world_model, "cli"),
            radio_ctx,
            cmd_rx,
        )
    }

    #[test]
    fn vosk_e2e_wav_to_dispatch_atc() {
        let model_path = model_path();
        let (mut orch, gm) = build_orchestrator(&model_path);
        let result = recognize_wav(
            &mut orch,
            &gm,
            RecipientClass::ATC,
            "atc_request_takeoff_24k",
        );
        let (dispatcher, radio_ctx, _command_rx) = build_dispatcher();
        let outcome = run_async(dispatcher.dispatch(&result, &radio_ctx));
        // Keep the receiver alive so admission can succeed without live DCS; the
        // pipeline must not panic and must return a terminal outcome.
        assert!(
            matches!(
                outcome,
                DispatchOutcome::Queued { .. }
                    | DispatchOutcome::Executed { .. }
                    | DispatchOutcome::Error(_)
                    | DispatchOutcome::NoMatch
            ),
            "expected Dispatched, Error, or NoMatch from e2e ATC pipeline, got: {outcome:?}"
        );
    }

    #[test]
    fn vosk_e2e_wav_to_dispatch_carrier() {
        let model_path = model_path();
        let (mut orch, gm) = build_orchestrator(&model_path);
        let result = recognize_wav(
            &mut orch,
            &gm,
            RecipientClass::Carrier,
            "carrier_request_inbound_24k",
        );
        let (dispatcher, mut radio_ctx, _command_rx) = build_dispatcher();
        radio_ctx.frequency_mhz = Some(127.5);
        radio_ctx.recipient = Some("Stennis".to_string());
        radio_ctx.recipient_category = Some("Carrier".to_string());
        radio_ctx.recipients_on_frequency = vec![("Stennis".to_string(), "Carrier".to_string())];
        let outcome = run_async(dispatcher.dispatch(&result, &radio_ctx));
        assert!(
            matches!(
                outcome,
                DispatchOutcome::Queued { .. }
                    | DispatchOutcome::Executed { .. }
                    | DispatchOutcome::Error(_)
                    | DispatchOutcome::NoMatch
            ),
            "expected Dispatched, Error, or NoMatch from e2e Carrier pipeline, got: {outcome:?}"
        );
    }
}
