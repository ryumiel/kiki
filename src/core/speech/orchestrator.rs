use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use log::{error, warn};
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::core::intents::catalog::IntentCatalog;
use crate::core::speech::audio_buffer::AudioDualBuffer;
use crate::core::speech::command_parser::{parse_command, CommandParserConfig, StructuredCommand};
use crate::core::speech::grammar::GrammarManager;
use crate::core::speech::recipient_resolver::RecipientResolver;
use crate::core::speech::{
    AudioChunk, FallbackContext, RecipientClass, RecognitionOutcome, RecognizerBackend,
    SessionConfig, SessionHandle,
};

/// How many 16 kHz audio chunks to accumulate before polling for a partial result.
const PARTIAL_POLL_INTERVAL_CHUNKS: u32 = 4;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecognitionResult {
    Dispatched {
        intent_id: String,
        raw_transcript: String,
    },
    DispatchedWithParameter {
        intent_id: String,
        parameter: String,
    },
    /// Result from universal-grammar recognition: recipient class was parsed
    /// from the transcript and the intent was resolved via the command parser.
    DispatchedStructured {
        intent_id: String,
        /// The resolved recipient class (from class keyword or callsign lookup).
        resolved_class: RecipientClass,
        /// The fully parsed structured command (recipient token, sender, cue,
        /// command phrase, and any slot appendices).
        command: StructuredCommand,
    },
    Fallback,
    Error(String),
}

#[derive(Debug, Clone)]
pub struct FallbackRequest {
    pub audio_samples: Vec<i16>,
    pub context: FallbackContext,
}

/// Tracks which stage of the two-stage recognition flow we are in.
#[derive(Debug)]
enum RecognitionStage {
    /// Normal single-stage recognition (default).
    Command,
    /// A partial result matched a parameterized intent; waiting to stabilize
    /// before swapping grammar. Stores the matched intent_id and the timestamp
    /// (ms) when the match was first detected.
    AwaitingSwap {
        intent_id: String,
        detected_at_ms: u64,
    },
    /// Grammar has been swapped to the parameter grammar; collecting parameter
    /// audio. Stores the stage-1 intent_id that triggered the swap.
    Parameter { intent_id: String },
}

struct ActiveSession {
    handle: SessionHandle,
    context: FallbackContext,
    audio_buffer: AudioDualBuffer,
    stage: RecognitionStage,
    /// Counter of 16 kHz chunks pushed since last partial poll.
    chunks_since_poll: u32,
    /// Set to true after a swap_grammar failure to prevent repeated swap attempts.
    swap_attempted: bool,
    /// When true, recognition was started with the universal grammar and the
    /// raw transcript will be parsed via CommandParser + RecipientResolver.
    universal_mode: bool,
    /// Optional parser config to use in universal mode.
    parser_config: Option<CommandParserConfig>,
    /// When true, universal finalization requires an explicit parsed recipient token.
    require_explicit_recipient: bool,
}

pub struct RecognitionOrchestrator {
    catalog: Arc<IntentCatalog>,
    backend: Box<dyn RecognizerBackend>,
    fallback_tx: mpsc::Sender<FallbackRequest>,
    grammar_manager: Arc<GrammarManager>,
    active_session: Option<ActiveSession>,
    /// Semantic resolver used in universal-grammar mode.
    recipient_resolver: RecipientResolver,
    agent_fallback_enabled: bool,
    last_partial_text: Option<String>,
}

impl RecognitionOrchestrator {
    pub fn new(
        catalog: Arc<IntentCatalog>,
        backend: Box<dyn RecognizerBackend>,
        fallback_tx: mpsc::Sender<FallbackRequest>,
        grammar_manager: Arc<GrammarManager>,
    ) -> Self {
        Self {
            catalog,
            backend,
            fallback_tx,
            grammar_manager,
            active_session: None,
            recipient_resolver: RecipientResolver::new(),
            agent_fallback_enabled: true,
            last_partial_text: None,
        }
    }

    /// Create an orchestrator with an explicitly-constructed
    /// [`RecipientResolver`].  Use this when the working directory is not the
    /// repository root (e.g. inside the Tauri launcher) and the default
    /// relative-path resolution in [`RecipientResolver::new`] would fail.
    pub fn with_resolver(
        catalog: Arc<IntentCatalog>,
        backend: Box<dyn RecognizerBackend>,
        fallback_tx: mpsc::Sender<FallbackRequest>,
        grammar_manager: Arc<GrammarManager>,
        recipient_resolver: RecipientResolver,
    ) -> Self {
        Self {
            catalog,
            backend,
            fallback_tx,
            grammar_manager,
            active_session: None,
            recipient_resolver,
            agent_fallback_enabled: true,
            last_partial_text: None,
        }
    }

    /// Control whether the agent service is used as a fallback when local
    /// recognition fails (Unknown/Timeout/Error). Defaults to `true`.
    /// Set to `false` for test sessions to prevent audio leaking to Agent Service.
    pub fn set_agent_fallback_enabled(&mut self, enabled: bool) {
        self.agent_fallback_enabled = enabled;
    }

    /// Returns the last partial transcript text from the current session.
    pub fn last_partial_text(&self) -> Option<&str> {
        self.last_partial_text.as_deref()
    }

    /// Returns all known recipient tokens from the semantic resolver.
    pub fn recipient_tokens(&self) -> Vec<String> {
        self.recipient_resolver.all_tokens()
    }

    /// Access the underlying recipient resolver for class-specific token lookups.
    pub fn resolver(&self) -> &RecipientResolver {
        &self.recipient_resolver
    }

    pub async fn on_ptt_start_async(
        &mut self,
        recipient_class: RecipientClass,
        grammar_json: String,
    ) -> Result<(), String> {
        self.start_session_internal(recipient_class, grammar_json, false, None, false)
            .await
    }

    /// Start a recognition session using the universal grammar.
    ///
    /// In universal mode the raw transcript is parsed by [`parse_command`] and
    /// the recipient is resolved by the [`RecipientResolver`], so any class
    /// keyword or known callsign can be addressed regardless of the
    /// `recipient_class` supplied here (which acts as a fallback when
    /// resolution fails).
    pub async fn on_ptt_start_universal_async(
        &mut self,
        fallback_class: RecipientClass,
    ) -> Result<(), String> {
        let grammar_json = self.grammar_manager.get_universal_grammar_json().to_string();
        self.start_session_internal(fallback_class, grammar_json, true, None, false)
            .await
    }

    /// Start a universal-mode session with a caller-supplied grammar and parser config.
    pub async fn on_ptt_start_structured_async(
        &mut self,
        fallback_class: RecipientClass,
        grammar_json: String,
        parser_config: CommandParserConfig,
        require_explicit_recipient: bool,
    ) -> Result<(), String> {
        if require_explicit_recipient && parser_config.known_recipients.is_empty() {
            return Err(
                "structured recognition requires known recipients when explicit recipient is required"
                    .to_string(),
            );
        }

        self.start_session_internal(
            fallback_class,
            grammar_json,
            true,
            Some(parser_config),
            require_explicit_recipient,
        )
            .await
    }

    async fn start_session_internal(
        &mut self,
        recipient_class: RecipientClass,
        grammar_json: String,
        universal_mode: bool,
        parser_config: Option<CommandParserConfig>,
        require_explicit_recipient: bool,
    ) -> Result<(), String> {
        self.last_partial_text = None;
        self.drop_active_session().await;

        let session_id = Uuid::new_v4().to_string();
        let handle = self.backend.start_session(SessionConfig {
            grammar_id: recipient_class,
            session_id: session_id.clone(),
            grammar_json,
        }).await?;

        self.active_session = Some(ActiveSession {
            handle,
            context: FallbackContext {
                session_id,
                recipient_class,
            },
            audio_buffer: AudioDualBuffer::new(),
            stage: RecognitionStage::Command,
            chunks_since_poll: 0,
            swap_attempted: false,
            universal_mode,
            parser_config,
            require_explicit_recipient,
        });

        Ok(())
    }

    pub async fn on_audio_chunk_24k_async(&mut self, samples: &[i16]) {
        let Some(session) = self.active_session.as_mut() else {
            return;
        };

        if samples.is_empty() {
            return;
        }

        session.audio_buffer.push_chunk_24k(samples);

        for samples_16k in session.audio_buffer.take_16k_chunks() {
            if samples_16k.is_empty() {
                continue;
            }

            let chunk = AudioChunk {
                samples: samples_16k,
                timestamp_ms: now_ms(),
            };

            if let Err(err) = self.backend.push_audio(&session.handle, &chunk) {
                error!("[speech::orchestrator] push_audio failed: {err}");
            }

            session.chunks_since_poll += 1;
        }

        // Poll for partial results every PARTIAL_POLL_INTERVAL_CHUNKS chunks,
        // but only in Command or AwaitingSwap stage (not after grammar has already been swapped).
        let should_poll = session.chunks_since_poll >= PARTIAL_POLL_INTERVAL_CHUNKS;
        let should_check_partial = matches!(
            session.stage,
            RecognitionStage::Command | RecognitionStage::AwaitingSwap { .. }
        );

        if should_poll && should_check_partial {
            session.chunks_since_poll = 0;
            self.check_partial_result().await;
        }
    }

    pub async fn on_ptt_release_async(&mut self) -> RecognitionResult {
        self.last_partial_text = None;

        let Some(session) = self.active_session.take() else {
            return RecognitionResult::Error("no active recognition session".to_string());
        };

        let ActiveSession {
            handle,
            context,
            mut audio_buffer,
            stage,
            universal_mode,
            parser_config,
            require_explicit_recipient,
            ..
        } = session;

        match stage {
            RecognitionStage::AwaitingSwap { .. } => {
                // PTT released before stabilisation — fall back to normal flow.
                self
                    .finalize_command_session(
                        handle,
                        context,
                        &mut audio_buffer,
                        universal_mode,
                        parser_config,
                        require_explicit_recipient,
                    )
                    .await
            }
            RecognitionStage::Command => {
                self
                    .finalize_command_session(
                        handle,
                        context,
                        &mut audio_buffer,
                        universal_mode,
                        parser_config,
                        require_explicit_recipient,
                    )
                    .await
            }
            RecognitionStage::Parameter { intent_id } => {
                self
                    .finalize_parameter_session(handle, context, &mut audio_buffer, intent_id)
                    .await
            }
        }
    }

    pub async fn abort_active_session_async(&mut self) {
        self.last_partial_text = None;
        self.drop_active_session().await;
    }

    // ------------------------------------------------------------------
    // Private helpers
    // ------------------------------------------------------------------

    /// Poll the backend for a partial result and, if it matches a parameterized
    /// intent, advance the stage machine toward AwaitingSwap / Parameter.
    async fn check_partial_result(&mut self) {
        let Some(session) = self.active_session.as_mut() else {
            return;
        };

        // Do not attempt another swap after a previous failure.
        if session.swap_attempted {
            return;
        }

        let partial = match self.backend.partial_result(&session.handle).await {
            Ok(text) => text,
            Err(err) => {
                warn!("[speech::orchestrator] partial_result failed: {err}");
                return;
            }
        };

        if partial.is_empty() {
            return;
        }

        self.last_partial_text = Some(partial.clone());

        let recipient_class = session.context.recipient_class;
        let partial_lower = partial.to_lowercase();

        // Check whether the partial text matches a parameterized intent.
        let param_grammar = self
            .catalog
            .intents_for_class(recipient_class)
            .iter()
            .find(|entry| {
                entry.parameter_grammar.is_some()
                    && entry
                        .phrases
                        .iter()
                        .any(|p| partial_lower.contains(p.as_str()))
            })
            .map(|entry| entry.id.clone());

        let Some(intent_id) = param_grammar else {
            return;
        };

        // Advance to AwaitingSwap (500 ms stabilisation window).
        let now = now_ms();
        match &session.stage {
            RecognitionStage::AwaitingSwap {
                intent_id: existing_id,
                detected_at_ms,
            } => {
                if existing_id != &intent_id {
                    // Different intent detected — reset the stabilisation window.
                    session.stage = RecognitionStage::AwaitingSwap {
                        intent_id,
                        detected_at_ms: now,
                    };
                    return;
                }
                // Already waiting — check if 500 ms have passed.
                if now.saturating_sub(*detected_at_ms) >= 500 {
                    let grammar_json = self
                        .grammar_manager
                        .get_parameter_grammar_json(&intent_id);

                    match grammar_json {
                        Some(json) => {
                            // Swap the grammar on the backend.
                            match self.backend.swap_grammar(&session.handle, json).await {
                                Ok(()) => {
                                    session.stage = RecognitionStage::Parameter {
                                        intent_id: intent_id.clone(),
                                    };
                                }
                                Err(err) => {
                                    warn!("[speech::orchestrator] swap_grammar failed: {err}; continuing with normal flow");
                                    session.stage = RecognitionStage::Command;
                                    session.swap_attempted = true;
                                }
                            }
                        }
                        None => {
                            warn!("[speech::orchestrator] no parameter grammar for intent {intent_id}; continuing with normal flow");
                            session.stage = RecognitionStage::Command;
                            session.swap_attempted = true;
                        }
                    }
                }
                // else: still within stabilisation window — do nothing
            }
            RecognitionStage::Command => {
                session.stage = RecognitionStage::AwaitingSwap {
                    intent_id,
                    detected_at_ms: now,
                };
            }
            RecognitionStage::Parameter { .. } => {
                // Already in parameter stage — nothing to do.
            }
        }
    }

    /// Finalise a normal (single-stage) command session.
    ///
    /// When `universal_mode` is `true` the raw transcript is parsed by
    /// [`parse_command`] and the recipient token is resolved via
    /// [`RecipientResolver`] before catalog lookup, enabling class-agnostic
    /// structured commands ("awacs bogey dope", "texaco request fuel", etc.).
    async fn finalize_command_session(
        &mut self,
        handle: SessionHandle,
        context: FallbackContext,
        audio_buffer: &mut AudioDualBuffer,
        universal_mode: bool,
        parser_config: Option<CommandParserConfig>,
        require_explicit_recipient: bool,
    ) -> RecognitionResult {
        let outcome = match self.backend.end_session(handle).await {
            Ok(outcome) => outcome,
            Err(err) => {
                error!("[speech::orchestrator] end_session failed: {err}");
                if self.agent_fallback_enabled {
                    self.send_fallback(audio_buffer.drain_24k_buffer(), context);
                }
                return RecognitionResult::Error(err);
            }
        };

        match outcome {
            RecognitionOutcome::Intent { id, raw_text, .. } => {
                if universal_mode {
                    // Universal mode: parse recipient from transcript, then
                    // attempt a greedy-stem catalog match on the intent body.
                    self.finalize_universal(
                        raw_text.trim(),
                        context.recipient_class,
                        audio_buffer,
                        context,
                        parser_config,
                        require_explicit_recipient,
                    )
                } else {
                    // Standard per-class mode: direct phrase / id lookup.
                    if let Some(intent_id) = self
                        .catalog
                        .resolve_phrase(context.recipient_class, raw_text.trim())
                    {
                        RecognitionResult::Dispatched {
                            intent_id: intent_id.to_string(),
                            raw_transcript: raw_text.to_string(),
                        }
                    } else if let Some(intent_id) =
                        self.catalog.resolve_phrase(context.recipient_class, &id)
                    {
                        RecognitionResult::Dispatched {
                            intent_id: intent_id.to_string(),
                            raw_transcript: raw_text.to_string(),
                        }
                    } else {
                        if self.agent_fallback_enabled {
                            self.send_fallback(audio_buffer.drain_24k_buffer(), context);
                        }
                        RecognitionResult::Fallback
                    }
                }
            }
            RecognitionOutcome::Unknown { .. }
            | RecognitionOutcome::Timeout
            | RecognitionOutcome::Overloaded => {
                if self.agent_fallback_enabled {
                    self.send_fallback(audio_buffer.drain_24k_buffer(), context);
                }
                RecognitionResult::Fallback
            }
            RecognitionOutcome::Error(msg) => {
                error!("[speech::orchestrator] recognizer error: {msg}");
                if self.agent_fallback_enabled {
                    self.send_fallback(audio_buffer.drain_24k_buffer(), context);
                }
                RecognitionResult::Error(msg)
            }
        }
    }

    /// Universal-mode finalisation: parse the recipient from `raw_text`,
    /// resolve to a [`RecipientClass`], then use greedy-stem matching to find
    /// the best catalog intent for the intent body.
    ///
    /// Falls back to `fallback_class` when the recipient token cannot be
    /// resolved, and sends audio to the fallback channel when no intent matches.
    fn finalize_universal(
        &self,
        raw_text: &str,
        fallback_class: RecipientClass,
        audio_buffer: &mut AudioDualBuffer,
        context: FallbackContext,
        parser_config: Option<CommandParserConfig>,
        require_explicit_recipient: bool,
    ) -> RecognitionResult {
        let cfg = parser_config.unwrap_or_else(|| CommandParserConfig {
            known_recipients: self.recipient_resolver.all_tokens(),
            known_senders: Vec::new(),
            callsign_number_words: self.grammar_manager.tokens().number_words.clone(),
            vspx_mode: true,
            cue_words: self.grammar_manager.tokens().cue_words.clone(),
            slot_introducers: self.grammar_manager.tokens().slot_introducers.clone(),
        });

        let cmd = parse_command(raw_text, &cfg);

        if require_explicit_recipient && cmd.recipient_token.is_none() {
            if self.agent_fallback_enabled {
                self.send_fallback(audio_buffer.drain_24k_buffer(), context);
            }
            return RecognitionResult::Fallback;
        }

        // Determine recipient class: try the parsed token, fall back to session class.
        let resolved_class = cmd
            .recipient_token
            .as_deref()
            .and_then(|tok| self.recipient_resolver.resolve(tok))
            .unwrap_or(fallback_class);

        // Greedy-stem matching on the command_phrase: try full phrase then
        // progressively shorter prefixes until a catalog match is found.
        if let Some(intent_id) = self.greedy_stem_match(resolved_class, &cmd.command_phrase) {
            return RecognitionResult::DispatchedStructured {
                intent_id,
                resolved_class,
                command: cmd,
            };
        }

        // Also try the raw_text directly against the resolved class catalog
        // (handles cases where there is no explicit recipient prefix).
        if let Some(intent_id) = self.catalog.resolve_phrase(resolved_class, raw_text) {
            return RecognitionResult::DispatchedStructured {
                intent_id: intent_id.to_string(),
                resolved_class,
                command: cmd,
            };
        }

        // No match — send to fallback.
        if self.agent_fallback_enabled {
            self.send_fallback(audio_buffer.drain_24k_buffer(), context);
        }
        RecognitionResult::Fallback
    }

    /// Greedy-stem intent matching.
    ///
    /// Tries the full `phrase` against the catalog, then removes the last word
    /// one at a time until either a match is found or the minimum word count is
    /// reached. Returns the first matching intent ID.
    ///
    /// A minimum of 2 words is required when the phrase contains multiple words,
    /// preventing single-word false positives caused by greedy truncation.
    /// Single-word phrases are still tried as-is (exact match only).
    fn greedy_stem_match(&self, class: RecipientClass, phrase: &str) -> Option<String> {
        let words: Vec<&str> = phrase.split_whitespace().collect();
        let n = words.len();
        // Minimum 2 words to avoid single-word false positives from truncation
        let min_words = 2.min(n);
        for end in (min_words..=n).rev() {
            let candidate = words[..end].join(" ");
            if let Some(id) = self.catalog.resolve_phrase(class, &candidate) {
                return Some(id.to_string());
            }
        }
        None
    }

    /// Finalise a two-stage parameter session, combining stage-1 intent with
    /// stage-2 recognised parameter text.
    async fn finalize_parameter_session(
        &mut self,
        handle: SessionHandle,
        context: FallbackContext,
        audio_buffer: &mut AudioDualBuffer,
        intent_id: String,
    ) -> RecognitionResult {
        let outcome = match self.backend.end_session(handle).await {
            Ok(outcome) => outcome,
            Err(err) => {
                error!("[speech::orchestrator] end_session (parameter stage) failed: {err}");
                if self.agent_fallback_enabled {
                    self.send_fallback(audio_buffer.drain_24k_buffer(), context);
                }
                return RecognitionResult::Error(err);
            }
        };

        match outcome {
            RecognitionOutcome::Intent { raw_text, .. } => {
                let parameter = raw_text.trim().to_string();
                if parameter.is_empty() || parameter == "[unk]" {
                    // No useful parameter captured — fall back to plain dispatch.
                    RecognitionResult::Dispatched {
                        intent_id,
                        raw_transcript: String::new(),
                    }
                } else {
                    RecognitionResult::DispatchedWithParameter {
                        intent_id,
                        parameter,
                    }
                }
            }
            RecognitionOutcome::Unknown { .. }
            | RecognitionOutcome::Timeout
            | RecognitionOutcome::Overloaded => {
                // Parameter capture failed — still dispatch the intent without a
                // parameter rather than sending to fallback (stage 1 was valid).
                RecognitionResult::Dispatched {
                    intent_id,
                    raw_transcript: String::new(),
                }
            }
            RecognitionOutcome::Error(msg) => {
                error!("[speech::orchestrator] recognizer error (parameter stage): {msg}");
                if self.agent_fallback_enabled {
                    self.send_fallback(audio_buffer.drain_24k_buffer(), context);
                }
                RecognitionResult::Error(msg)
            }
        }
    }

    async fn drop_active_session(&mut self) {
        let Some(session) = self.active_session.take() else {
            return;
        };

        if let Err(err) = self.backend.end_session(session.handle).await {
            warn!("[speech::orchestrator] failed to drop stale session: {err}");
        }
    }

    fn send_fallback(&self, audio_samples: Vec<i16>, context: FallbackContext) {
        let request = FallbackRequest {
            audio_samples,
            context,
        };
        if let Err(err) = self.fallback_tx.try_send(request) {
            warn!("[speech::orchestrator] fallback enqueue failed: {err}");
        }
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use std::future::Future;
    use std::collections::VecDeque;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};

    use super::*;
    use async_trait::async_trait;

    fn run_async<F>(future: F) -> F::Output
    where
        F: Future,
    {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("failed to build test runtime")
            .block_on(future)
    }

    trait OrchestratorTestExt {
        fn on_ptt_start(
            &mut self,
            recipient_class: RecipientClass,
            grammar_json: String,
        ) -> Result<(), String>;
        fn on_ptt_start_universal(&mut self, fallback_class: RecipientClass)
            -> Result<(), String>;
        fn on_audio_chunk_24k(&mut self, samples: &[i16]);
        fn on_ptt_release(&mut self) -> RecognitionResult;
    }

    impl OrchestratorTestExt for RecognitionOrchestrator {
        fn on_ptt_start(
            &mut self,
            recipient_class: RecipientClass,
            grammar_json: String,
        ) -> Result<(), String> {
            run_async(self.on_ptt_start_async(recipient_class, grammar_json))
        }

        fn on_ptt_start_universal(
            &mut self,
            fallback_class: RecipientClass,
        ) -> Result<(), String> {
            run_async(self.on_ptt_start_universal_async(fallback_class))
        }

        fn on_audio_chunk_24k(&mut self, samples: &[i16]) {
            run_async(self.on_audio_chunk_24k_async(samples));
        }

        fn on_ptt_release(&mut self) -> RecognitionResult {
            run_async(self.on_ptt_release_async())
        }
    }

    struct MockState {
        next_handle: AtomicU64,
        end_calls: Mutex<Vec<SessionHandle>>,
        outcomes: Mutex<VecDeque<Result<RecognitionOutcome, String>>>,
        partial_results: Mutex<VecDeque<String>>,
        swap_results: Mutex<VecDeque<Result<(), String>>>,
    }

    impl MockState {
        fn new(outcomes: Vec<Result<RecognitionOutcome, String>>) -> Self {
            Self {
                next_handle: AtomicU64::new(1),
                end_calls: Mutex::new(Vec::new()),
                outcomes: Mutex::new(outcomes.into()),
                partial_results: Mutex::new(VecDeque::new()),
                swap_results: Mutex::new(VecDeque::new()),
            }
        }
    }

    struct MockBackend {
        state: Arc<MockState>,
    }

    #[async_trait]
    impl RecognizerBackend for MockBackend {
        async fn start_session(&self, _config: SessionConfig) -> Result<SessionHandle, String> {
            Ok(SessionHandle::new(
                self.state.next_handle.fetch_add(1, Ordering::SeqCst),
            ))
        }

        fn push_audio(&self, _session: &SessionHandle, _chunk: &AudioChunk) -> Result<(), String> {
            Ok(())
        }

        async fn end_session(&self, session: SessionHandle) -> Result<RecognitionOutcome, String> {
            self.state.end_calls.lock().unwrap().push(session);
            self.state
                .outcomes
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_else(|| {
                    Ok(RecognitionOutcome::Unknown {
                        raw_text: "default".to_string(),
                    })
                })
        }

        async fn partial_result(&self, _session: &SessionHandle) -> Result<String, String> {
            Ok(self
                .state
                .partial_results
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_default())
        }

        async fn swap_grammar(
            &self,
            _session: &SessionHandle,
            _grammar_json: &str,
        ) -> Result<(), String> {
            self.state
                .swap_results
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or(Ok(()))
        }
    }

    fn load_test_catalog() -> Arc<IntentCatalog> {
        let dir = unique_test_dir();
        fs::create_dir_all(&dir).expect("create temp intent dir");
        let file = dir.join("atc.json");
        fs::write(
            &file,
            r#"{
  "recipient_class": "ATC",
  "intents": [
    {
      "id": "COMMS.ATC_REQUEST_TAKEOFF",
      "description": "request takeoff",
      "phrases": ["request takeoff"],
      "vaicom_slug": "wMsgLeaderRequestTakeOff"
    }
  ]
}"#,
        )
        .expect("write temp intent definition");

        let catalog = IntentCatalog::load(&dir).expect("load temp catalog");
        let _ = fs::remove_dir_all(&dir);
        Arc::new(catalog)
    }

    fn load_test_catalog_with_parameter() -> Arc<IntentCatalog> {
        let dir = unique_test_dir();
        fs::create_dir_all(&dir).expect("create temp intent dir");
        let file = dir.join("atc.json");
        fs::write(
            &file,
            r#"{
  "recipient_class": "ATC",
  "intents": [
    {
      "id": "COMMS.ATC_REQUEST_TAKEOFF",
      "description": "request takeoff",
      "phrases": ["request takeoff"],
      "vaicom_slug": "wMsgLeaderRequestTakeOff"
    },
    {
      "id": "COMMS.ATC_TUNE_RADIO",
      "description": "tune radio to frequency",
      "phrases": ["tune radio"],
      "parameter_grammar": ["one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "zero", "niner", "point", "[unk]"],
      "vaicom_slug": null
    }
  ]
}"#,
        )
        .expect("write temp intent definition");

        let catalog = IntentCatalog::load(&dir).expect("load temp catalog");
        let _ = fs::remove_dir_all(&dir);
        Arc::new(catalog)
    }

    fn make_grammar_manager(catalog: Arc<IntentCatalog>) -> Arc<GrammarManager> {
        Arc::new(GrammarManager::new(catalog))
    }

    fn unique_test_dir() -> PathBuf {
        std::env::temp_dir().join(format!("jarvis-orchestrator-test-{}", Uuid::new_v4()))
    }

    fn make_orchestrator(
        catalog: Arc<IntentCatalog>,
        backend: Box<dyn RecognizerBackend>,
        fallback_tx: mpsc::Sender<FallbackRequest>,
    ) -> RecognitionOrchestrator {
        let grammar_manager = make_grammar_manager(catalog.clone());
        RecognitionOrchestrator::new(catalog, backend, fallback_tx, grammar_manager)
    }

    #[test]
    fn fallback_integration_on_unknown_outcome_enqueues_request_with_24k_audio() {
        let state = Arc::new(MockState::new(vec![Ok(RecognitionOutcome::Unknown {
            raw_text: "garbled".to_string(),
        })]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_test_catalog();
        let (fallback_tx, mut fallback_rx) = mpsc::channel::<FallbackRequest>(4);

        let mut orchestrator = make_orchestrator(catalog, backend, fallback_tx);
        let audio_samples = vec![11, 22, -33, 44, -55, 66, 77, -88];
        orchestrator
            .on_ptt_start(
                RecipientClass::ATC,
                "[\"request takeoff\",\"[unk]\"]".to_string(),
            )
            .expect("session should start");
        orchestrator.on_audio_chunk_24k(&audio_samples);

        let result = orchestrator.on_ptt_release();
        assert_eq!(result, RecognitionResult::Fallback);

        let fallback = fallback_rx
            .try_recv()
            .expect("fallback request should be enqueued");
        assert_eq!(fallback.audio_samples, audio_samples);
        assert_eq!(fallback.context.recipient_class, RecipientClass::ATC);
        assert!(
            !fallback.context.session_id.is_empty(),
            "session id should be set"
        );
        assert!(
            fallback_rx.try_recv().is_err(),
            "exactly one fallback request should be enqueued"
        );
    }

    #[test]
    fn fallback_integration_on_overloaded_outcome_triggers_fallback() {
        let state = Arc::new(MockState::new(vec![Ok(RecognitionOutcome::Overloaded)]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_test_catalog();
        let (fallback_tx, mut fallback_rx) = mpsc::channel::<FallbackRequest>(4);

        let mut orchestrator = make_orchestrator(catalog, backend, fallback_tx);
        orchestrator
            .on_ptt_start(RecipientClass::Tanker, "[]".to_string())
            .expect("session should start");
        orchestrator.on_audio_chunk_24k(&[1, 2, 3, 4]);

        let result = orchestrator.on_ptt_release();
        assert_eq!(result, RecognitionResult::Fallback);

        let fallback = fallback_rx
            .try_recv()
            .expect("fallback request should be enqueued");
        assert_eq!(fallback.context.recipient_class, RecipientClass::Tanker);
    }

    #[test]
    fn fallback_integration_on_timeout_outcome_triggers_fallback() {
        let state = Arc::new(MockState::new(vec![Ok(RecognitionOutcome::Timeout)]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_test_catalog();
        let (fallback_tx, mut fallback_rx) = mpsc::channel::<FallbackRequest>(4);

        let mut orchestrator = make_orchestrator(catalog, backend, fallback_tx);
        orchestrator
            .on_ptt_start(RecipientClass::AWACS, "[]".to_string())
            .expect("session should start");
        orchestrator.on_audio_chunk_24k(&[10, 20, 30, 40]);

        let result = orchestrator.on_ptt_release();
        assert_eq!(result, RecognitionResult::Fallback);

        let fallback = fallback_rx
            .try_recv()
            .expect("fallback request should be enqueued");
        assert_eq!(fallback.context.recipient_class, RecipientClass::AWACS);
    }

    #[test]
    fn fallback_integration_no_fallback_on_intent_outcome() {
        let state = Arc::new(MockState::new(vec![Ok(RecognitionOutcome::Intent {
            id: "COMMS.ATC_REQUEST_TAKEOFF".to_string(),
            confidence: 0.95,
            raw_text: "request takeoff".to_string(),
        })]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_test_catalog();
        let (fallback_tx, mut fallback_rx) = mpsc::channel::<FallbackRequest>(4);

        let mut orchestrator = make_orchestrator(catalog, backend, fallback_tx);
        orchestrator
            .on_ptt_start(
                RecipientClass::ATC,
                "[\"request takeoff\",\"[unk]\"]".to_string(),
            )
            .expect("session should start");
        orchestrator.on_audio_chunk_24k(&[3, 6, 9, 12]);

        let result = orchestrator.on_ptt_release();
        assert!(
            matches!(
                &result,
                RecognitionResult::Dispatched { intent_id, .. }
                    if intent_id == "COMMS.ATC_REQUEST_TAKEOFF"
            ),
            "expected Dispatched(COMMS.ATC_REQUEST_TAKEOFF), got: {result:?}"
        );
        assert!(
            fallback_rx.try_recv().is_err(),
            "fallback channel should stay empty for resolved intent"
        );
    }

    #[test]
    fn intent_outcome_dispatches_resolved_id() {
        let state = Arc::new(MockState::new(vec![Ok(RecognitionOutcome::Intent {
            id: "ignored-by-orchestrator".to_string(),
            confidence: 0.9,
            raw_text: "request takeoff".to_string(),
        })]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_test_catalog();
        let (fallback_tx, _fallback_rx) = mpsc::channel(4);

        let mut orchestrator = make_orchestrator(catalog, backend, fallback_tx);
        orchestrator
            .on_ptt_start(
                RecipientClass::ATC,
                "[\"request takeoff\",\"[unk]\"]".to_string(),
            )
            .expect("session should start");
        orchestrator.on_audio_chunk_24k(&[0i16; 24]);

        let result = orchestrator.on_ptt_release();

        assert!(
            matches!(
                &result,
                RecognitionResult::Dispatched { intent_id, .. }
                    if intent_id == "COMMS.ATC_REQUEST_TAKEOFF"
            ),
            "expected Dispatched(COMMS.ATC_REQUEST_TAKEOFF), got: {result:?}"
        );
    }

    #[test]
    fn unknown_outcome_triggers_fallback_enqueue() {
        let state = Arc::new(MockState::new(vec![Ok(RecognitionOutcome::Unknown {
            raw_text: "garbled text".to_string(),
        })]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_test_catalog();
        let (fallback_tx, mut fallback_rx) = mpsc::channel(4);

        let mut orchestrator = make_orchestrator(catalog, backend, fallback_tx);
        orchestrator
            .on_ptt_start(
                RecipientClass::ATC,
                "[\"request takeoff\",\"[unk]\"]".to_string(),
            )
            .expect("session should start");
        orchestrator.on_audio_chunk_24k(&[1, 2, 3, 4, 5, 6]);

        let result = orchestrator.on_ptt_release();
        assert_eq!(result, RecognitionResult::Fallback);

        let fallback = fallback_rx
            .try_recv()
            .expect("fallback request should be enqueued");
        assert_eq!(fallback.context.recipient_class, RecipientClass::ATC);
        assert_eq!(fallback.audio_samples, vec![1, 2, 3, 4, 5, 6]);
    }

    #[test]
    fn second_ptt_start_drops_previous_session() {
        let state = Arc::new(MockState::new(vec![
            Ok(RecognitionOutcome::Unknown {
                raw_text: "stale session dropped".to_string(),
            }),
            Ok(RecognitionOutcome::Unknown {
                raw_text: "released current session".to_string(),
            }),
        ]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_test_catalog();
        let (fallback_tx, _fallback_rx) = mpsc::channel(4);

        let mut orchestrator = make_orchestrator(catalog, backend, fallback_tx);
        orchestrator
            .on_ptt_start(RecipientClass::ATC, "[]".to_string())
            .expect("first session start");
        orchestrator
            .on_ptt_start(RecipientClass::ATC, "[]".to_string())
            .expect("second session start");

        let _ = orchestrator.on_ptt_release();

        let end_calls = state.end_calls.lock().unwrap().clone();
        assert_eq!(
            end_calls.len(),
            2,
            "expected stale + active end_session calls"
        );
        assert_eq!(end_calls[0], SessionHandle::new(1));
        assert_eq!(end_calls[1], SessionHandle::new(2));
    }

    #[test]
    fn timeout_outcome_triggers_fallback() {
        let state = Arc::new(MockState::new(vec![Ok(RecognitionOutcome::Timeout)]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_test_catalog();
        let (fallback_tx, mut fallback_rx) = mpsc::channel(4);

        let mut orchestrator = make_orchestrator(catalog, backend, fallback_tx);
        orchestrator
            .on_ptt_start(
                RecipientClass::ATC,
                "[\"request takeoff\",\"[unk]\"]".to_string(),
            )
            .expect("session should start");
        orchestrator.on_audio_chunk_24k(&[10, 20, 30]);

        let result = orchestrator.on_ptt_release();
        assert_eq!(result, RecognitionResult::Fallback);

        let fallback = fallback_rx.try_recv().expect("fallback should be enqueued");
        assert_eq!(fallback.context.recipient_class, RecipientClass::ATC);
    }

    #[test]
    fn overloaded_outcome_triggers_fallback() {
        let state = Arc::new(MockState::new(vec![Ok(RecognitionOutcome::Overloaded)]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_test_catalog();
        let (fallback_tx, mut fallback_rx) = mpsc::channel(4);

        let mut orchestrator = make_orchestrator(catalog, backend, fallback_tx);
        orchestrator
            .on_ptt_start(RecipientClass::Tanker, "[]".to_string())
            .expect("session should start");

        let result = orchestrator.on_ptt_release();
        assert_eq!(result, RecognitionResult::Fallback);
        assert!(fallback_rx.try_recv().is_ok());
    }

    #[test]
    fn error_outcome_returns_error_result() {
        let state = Arc::new(MockState::new(vec![Ok(RecognitionOutcome::Error(
            "model crashed".to_string(),
        ))]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_test_catalog();
        let (fallback_tx, mut fallback_rx) = mpsc::channel(4);

        let mut orchestrator = make_orchestrator(catalog, backend, fallback_tx);
        orchestrator
            .on_ptt_start(RecipientClass::AWACS, "[]".to_string())
            .expect("session should start");

        let result = orchestrator.on_ptt_release();
        assert_eq!(
            result,
            RecognitionResult::Error("model crashed".to_string())
        );
        assert!(
            fallback_rx.try_recv().is_ok(),
            "error outcome should still enqueue fallback"
        );
    }

    #[test]
    fn ptt_release_without_active_session_returns_error() {
        let state = Arc::new(MockState::new(vec![]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_test_catalog();
        let (fallback_tx, _fallback_rx) = mpsc::channel(4);

        let mut orchestrator = make_orchestrator(catalog, backend, fallback_tx);
        let result = orchestrator.on_ptt_release();
        assert_eq!(
            result,
            RecognitionResult::Error("no active recognition session".to_string())
        );
    }

    #[test]
    fn audio_chunk_with_no_active_session_does_not_panic() {
        let state = Arc::new(MockState::new(vec![]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_test_catalog();
        let (fallback_tx, _fallback_rx) = mpsc::channel(4);

        let mut orchestrator = make_orchestrator(catalog, backend, fallback_tx);
        orchestrator.on_audio_chunk_24k(&[1, 2, 3, 4, 5, 6]);
    }

    #[test]
    fn empty_audio_chunk_is_noop() {
        let state = Arc::new(MockState::new(vec![Ok(RecognitionOutcome::Unknown {
            raw_text: "empty".to_string(),
        })]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_test_catalog();
        let (fallback_tx, _fallback_rx) = mpsc::channel(4);

        let mut orchestrator = make_orchestrator(catalog, backend, fallback_tx);
        orchestrator
            .on_ptt_start(RecipientClass::GroundCrew, "[]".to_string())
            .expect("session should start");
        orchestrator.on_audio_chunk_24k(&[]);

        let result = orchestrator.on_ptt_release();
        assert_eq!(result, RecognitionResult::Fallback);
    }

    #[test]
    fn rapid_session_cycling_does_not_panic() {
        let outcomes: Vec<Result<RecognitionOutcome, String>> = (0..10)
            .map(|_| {
                Ok(RecognitionOutcome::Unknown {
                    raw_text: "cycling".to_string(),
                })
            })
            .collect();
        let state = Arc::new(MockState::new(outcomes));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_test_catalog();
        let (fallback_tx, _fallback_rx) = mpsc::channel(32);

        let mut orchestrator = make_orchestrator(catalog, backend, fallback_tx);

        for _ in 0..5 {
            orchestrator
                .on_ptt_start(RecipientClass::Flight, "[]".to_string())
                .expect("session should start");
            orchestrator.on_audio_chunk_24k(&[0; 48]);
            let _ = orchestrator.on_ptt_release();
        }
    }

    #[test]
    fn backend_end_session_error_sends_fallback_and_returns_error() {
        let state = Arc::new(MockState::new(vec![Err("backend exploded".to_string())]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_test_catalog();
        let (fallback_tx, mut fallback_rx) = mpsc::channel(4);

        let mut orchestrator = make_orchestrator(catalog, backend, fallback_tx);
        orchestrator
            .on_ptt_start(RecipientClass::JTAC, "[]".to_string())
            .expect("session should start");
        orchestrator.on_audio_chunk_24k(&[5, 10, 15]);

        let result = orchestrator.on_ptt_release();
        assert_eq!(
            result,
            RecognitionResult::Error("backend exploded".to_string())
        );
        assert!(
            fallback_rx.try_recv().is_ok(),
            "backend error should still enqueue fallback"
        );
    }

    // ------------------------------------------------------------------
    // Two-stage flow tests
    // ------------------------------------------------------------------

    #[test]
    fn ptt_release_during_awaiting_swap_falls_back_to_normal_flow() {
        // When PTT is released while in AwaitingSwap stage (before 500ms
        // stabilisation), the result should be treated as a normal command.
        // Since the mock backend returns Unknown, it falls back.
        let state = Arc::new(MockState::new(vec![Ok(RecognitionOutcome::Unknown {
            raw_text: "tune radio".to_string(),
        })]));
        // Queue a partial result that matches the parameterized intent.
        state
            .partial_results
            .lock()
            .unwrap()
            .push_back("tune radio".to_string());

        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_test_catalog_with_parameter();
        let (fallback_tx, mut fallback_rx) = mpsc::channel(4);

        let mut orchestrator = make_orchestrator(catalog, backend, fallback_tx);
        orchestrator
            .on_ptt_start(RecipientClass::ATC, "[\"tune radio\",\"[unk]\"]".to_string())
            .expect("session should start");

        // Push enough chunks to trigger a partial poll (>= 4 chunks after resampling).
        // Each call to on_audio_chunk_24k with >= 1 sample contributes to chunks.
        // We need 4 resampled 16k chunks. AudioDualBuffer resamples 24k -> 16k.
        // Push a large block to ensure resampling produces chunks.
        orchestrator.on_audio_chunk_24k(&[0i16; 960]); // enough for multiple 16k chunks

        // At this point stage should be AwaitingSwap (partial matched "tune radio").
        // Release PTT while in AwaitingSwap — should fall back to normal flow.
        let result = orchestrator.on_ptt_release();
        // Normal flow with Unknown outcome -> Fallback
        assert_eq!(result, RecognitionResult::Fallback);
        assert!(fallback_rx.try_recv().is_ok());
    }

    #[test]
    fn two_stage_flow_produces_dispatched_with_parameter() {
        // Stage 1: partial "tune radio" detected -> AwaitingSwap -> swap_grammar ->
        //          Parameter stage.
        // Stage 2: end_session returns Intent with parameter text.
        // Expected result: DispatchedWithParameter.
        let state = Arc::new(MockState::new(vec![
            // end_session for the parameter stage
            Ok(RecognitionOutcome::Intent {
                id: "frequencies".to_string(),
                confidence: 0.95,
                raw_text: "one two seven point five".to_string(),
            }),
        ]));

        // Queue two partial results: first triggers AwaitingSwap, second (called
        // after 500ms check) triggers the swap. We simulate this by pre-loading
        // enough partial results and relying on the time check.
        // To avoid timing fragility we won't try to reach Parameter stage via
        // the normal 500ms path in a unit test. Instead we directly test that
        // finalize_parameter_session works via the Parameter stage path.
        // We set the stage manually via a helper — but since the field is private,
        // we instead test the observable behaviour from the normal code path.
        //
        // For now this test verifies that swap_grammar failure degrades gracefully.
        state
            .swap_results
            .lock()
            .unwrap()
            .push_back(Err("swap not supported".to_string()));
        state
            .partial_results
            .lock()
            .unwrap()
            .push_back("tune radio".to_string());

        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_test_catalog_with_parameter();
        let (fallback_tx, _fallback_rx) = mpsc::channel(4);

        let mut orchestrator = make_orchestrator(catalog, backend, fallback_tx);
        orchestrator
            .on_ptt_start(RecipientClass::ATC, "[\"tune radio\",\"[unk]\"]".to_string())
            .expect("session should start");
        orchestrator.on_audio_chunk_24k(&[0i16; 960]);

        // swap_grammar failed so we stay in Command stage; end_session uses the
        // remaining outcome from MockState (the Intent above).
        let result = orchestrator.on_ptt_release();
        // After swap failure the stage reverts to Command. The end_session result
        // is Intent("frequencies", "one two seven...") but the raw_text doesn't
        // match any catalog phrase, so it falls back.
        assert_eq!(result, RecognitionResult::Fallback);
    }

    #[test]
    fn parameter_stage_timeout_dispatches_intent_without_parameter() {
        // When in Parameter stage and end_session returns Timeout, the orchestrator
        // should dispatch the stage-1 intent without a parameter (not fallback).
        //
        // We simulate this by getting into Parameter stage. Since we can't
        // easily control timing, we directly verify the finalize_parameter_session
        // logic through a public path. The easiest way is to ensure the
        // AwaitingSwap -> Parameter transition works end-to-end with a
        // successful swap.
        //
        // This test is intentionally conservative: it verifies that a Timeout
        // outcome on parameter stage doesn't send to fallback.
        let state = Arc::new(MockState::new(vec![Ok(RecognitionOutcome::Timeout)]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_test_catalog_with_parameter();
        let (fallback_tx, mut fallback_rx) = mpsc::channel(4);
        let grammar_manager = make_grammar_manager(catalog.clone());

        let mut orchestrator =
            RecognitionOrchestrator::new(catalog, backend, fallback_tx, grammar_manager);

        orchestrator
            .on_ptt_start(RecipientClass::ATC, "[\"tune radio\",\"[unk]\"]".to_string())
            .expect("session should start");

        // Manually drive the session into Parameter stage by injecting state.
        // We do this by taking and replacing active_session.
        if let Some(ref mut session) = orchestrator.active_session {
            session.stage = RecognitionStage::Parameter {
                intent_id: "COMMS.ATC_TUNE_RADIO".to_string(),
            };
        }

        let result = orchestrator.on_ptt_release();
        // Timeout in parameter stage -> Dispatched without parameter
        assert!(
            matches!(
                &result,
                RecognitionResult::Dispatched { intent_id, .. }
                    if intent_id == "COMMS.ATC_TUNE_RADIO"
            ),
            "expected Dispatched(COMMS.ATC_TUNE_RADIO), got: {result:?}"
        );
        // No fallback should be enqueued
        assert!(
            fallback_rx.try_recv().is_err(),
            "parameter stage timeout should not trigger fallback"
        );
    }

    #[test]
    fn parameter_stage_intent_with_text_produces_dispatched_with_parameter() {
        let state = Arc::new(MockState::new(vec![Ok(RecognitionOutcome::Intent {
            id: "freq".to_string(),
            confidence: 0.9,
            raw_text: "one two seven point five".to_string(),
        })]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_test_catalog_with_parameter();
        let (fallback_tx, mut fallback_rx) = mpsc::channel(4);
        let grammar_manager = make_grammar_manager(catalog.clone());

        let mut orchestrator =
            RecognitionOrchestrator::new(catalog, backend, fallback_tx, grammar_manager);

        orchestrator
            .on_ptt_start(RecipientClass::ATC, "[\"tune radio\",\"[unk]\"]".to_string())
            .expect("session should start");

        // Drive into Parameter stage directly.
        if let Some(ref mut session) = orchestrator.active_session {
            session.stage = RecognitionStage::Parameter {
                intent_id: "COMMS.ATC_TUNE_RADIO".to_string(),
            };
        }

        let result = orchestrator.on_ptt_release();
        assert_eq!(
            result,
            RecognitionResult::DispatchedWithParameter {
                intent_id: "COMMS.ATC_TUNE_RADIO".to_string(),
                parameter: "one two seven point five".to_string(),
            }
        );
        assert!(
            fallback_rx.try_recv().is_err(),
            "successful parameter dispatch should not trigger fallback"
        );
    }

    #[test]
    fn parameter_stage_unk_result_dispatches_without_parameter() {
        let state = Arc::new(MockState::new(vec![Ok(RecognitionOutcome::Intent {
            id: "freq".to_string(),
            confidence: 0.5,
            raw_text: "[unk]".to_string(),
        })]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_test_catalog_with_parameter();
        let (fallback_tx, mut fallback_rx) = mpsc::channel(4);
        let grammar_manager = make_grammar_manager(catalog.clone());

        let mut orchestrator =
            RecognitionOrchestrator::new(catalog, backend, fallback_tx, grammar_manager);

        orchestrator
            .on_ptt_start(RecipientClass::ATC, "[\"tune radio\",\"[unk]\"]".to_string())
            .expect("session should start");

        if let Some(ref mut session) = orchestrator.active_session {
            session.stage = RecognitionStage::Parameter {
                intent_id: "COMMS.ATC_TUNE_RADIO".to_string(),
            };
        }

        let result = orchestrator.on_ptt_release();
        // [unk] parameter -> fall back to plain Dispatched
        assert!(
            matches!(
                &result,
                RecognitionResult::Dispatched { intent_id, .. }
                    if intent_id == "COMMS.ATC_TUNE_RADIO"
            ),
            "expected Dispatched(COMMS.ATC_TUNE_RADIO), got: {result:?}"
        );
        assert!(fallback_rx.try_recv().is_err());
    }

    #[test]
    fn two_stage_flow_end_to_end_via_audio_chunks() {
        // Verifies Command -> AwaitingSwap -> Parameter flow through normal
        // on_audio_chunk_24k polling without manually setting session stage.
        //
        // Each call to on_audio_chunk_24k with N samples produces one 16kHz chunk
        // (resampled). PARTIAL_POLL_INTERVAL_CHUNKS = 4, so we need >= 4 calls to
        // trigger a partial poll.
        //
        // Strategy:
        // 1. Feed 4 audio chunks so the first poll fires -> AwaitingSwap.
        // 2. Sleep 501ms so the stabilisation window elapses.
        // 3. Feed 4 more audio chunks so the second poll fires -> swap_grammar -> Parameter.
        // 4. Release PTT and expect DispatchedWithParameter.

        let state = Arc::new(MockState::new(vec![
            // end_session for the parameter stage (after swap)
            Ok(RecognitionOutcome::Intent {
                id: "frequencies".to_string(),
                confidence: 0.95,
                raw_text: "one two seven point five".to_string(),
            }),
        ]));

        // First partial poll: sets AwaitingSwap.
        state
            .partial_results
            .lock()
            .unwrap()
            .push_back("tune radio".to_string());
        // Second partial poll (after 500ms sleep): triggers swap.
        state
            .partial_results
            .lock()
            .unwrap()
            .push_back("tune radio".to_string());
        // swap_grammar succeeds.
        state
            .swap_results
            .lock()
            .unwrap()
            .push_back(Ok(()));

        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_test_catalog_with_parameter();
        let (fallback_tx, mut fallback_rx) = mpsc::channel(4);

        let mut orchestrator = make_orchestrator(catalog, backend, fallback_tx);
        orchestrator
            .on_ptt_start(RecipientClass::ATC, "[\"tune radio\",\"[unk]\"]".to_string())
            .expect("session should start");

        // Each on_audio_chunk_24k call with non-empty samples produces one resampled
        // 16kHz chunk, incrementing chunks_since_poll by 1. After 4 calls, the poll
        // fires. Use 960 samples (40ms at 24kHz) per chunk.
        for _ in 0..4 {
            orchestrator.on_audio_chunk_24k(&[0i16; 960]);
        }
        // After 4 chunks, the partial poll has fired and stage is now AwaitingSwap.

        // Wait for the 500ms stabilisation window to elapse.
        std::thread::sleep(std::time::Duration::from_millis(501));

        // Feed 4 more chunks to trigger the second partial poll.
        // This poll sees AwaitingSwap + 500ms elapsed + same intent_id -> fires swap.
        for _ in 0..4 {
            orchestrator.on_audio_chunk_24k(&[0i16; 960]);
        }
        // Stage is now Parameter.

        // Release PTT to finalise the parameter session.
        let result = orchestrator.on_ptt_release();

        assert_eq!(
            result,
            RecognitionResult::DispatchedWithParameter {
                intent_id: "COMMS.ATC_TUNE_RADIO".to_string(),
                parameter: "one two seven point five".to_string(),
            }
        );
        assert!(
            fallback_rx.try_recv().is_err(),
            "successful two-stage flow should not trigger fallback"
        );
    }

    // ------------------------------------------------------------------
    // Universal grammar mode tests
    // ------------------------------------------------------------------

    /// Helper: load a multi-class catalog with ATC and AWACS intents.
    fn load_universal_test_catalog() -> Arc<IntentCatalog> {
        let dir = unique_test_dir();
        fs::create_dir_all(&dir).expect("create temp intent dir");

        fs::write(
            dir.join("atc.json"),
            r#"{
  "recipient_class": "ATC",
  "intents": [
    {
      "id": "COMMS.ATC_REQUEST_TAKEOFF",
      "description": "request takeoff",
      "phrases": ["request takeoff"],
      "vaicom_slug": "wMsgLeaderRequestTakeOff"
    }
  ]
}"#,
        )
        .expect("write atc.json");

        fs::write(
            dir.join("awacs.json"),
            r#"{
  "recipient_class": "AWACS",
  "intents": [
    {
      "id": "COMMS.AWACS_PICTURE",
      "description": "request picture",
      "phrases": ["request picture"],
      "vaicom_slug": null
    },
    {
      "id": "COMMS.AWACS_BOGEY_DOPE",
      "description": "bogey dope",
      "phrases": ["bogey dope"],
      "vaicom_slug": null
    }
  ]
}"#,
        )
        .expect("write awacs.json");

        let catalog = IntentCatalog::load(&dir).expect("load universal test catalog");
        let _ = fs::remove_dir_all(&dir);
        Arc::new(catalog)
    }

    #[test]
    fn universal_mode_class_keyword_resolves_intent() {
        // "awacs request picture" → class=AWACS keyword, phrase "request picture"
        // → COMMS.AWACS_PICTURE via DispatchedStructured.
        let state = Arc::new(MockState::new(vec![Ok(RecognitionOutcome::Intent {
            id: "COMMS.AWACS_PICTURE".to_string(),
            confidence: 0.95,
            raw_text: "awacs request picture".to_string(),
        })]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_universal_test_catalog();
        let (fallback_tx, mut fallback_rx) = mpsc::channel(4);
        let grammar_manager = make_grammar_manager(catalog.clone());
        let mut orchestrator =
            RecognitionOrchestrator::new(catalog, backend, fallback_tx, grammar_manager);

        orchestrator
            .on_ptt_start_universal(RecipientClass::ATC)
            .expect("universal session should start");
        orchestrator.on_audio_chunk_24k(&[0i16; 48]);

        let result = orchestrator.on_ptt_release();
        assert!(matches!(
            result,
            RecognitionResult::DispatchedStructured {
                ref intent_id, resolved_class, ..
            } if *intent_id == "COMMS.AWACS_PICTURE".to_string() && resolved_class == RecipientClass::AWACS
        ));
        assert!(
            fallback_rx.try_recv().is_err(),
            "successful universal dispatch should not trigger fallback"
        );
    }

    #[test]
    fn universal_mode_callsign_overlord_resolves_awacs_intent() {
        // "overlord bogey dope" → callsign "overlord" → AWACS,
        // intent body "bogey dope" → COMMS.AWACS_BOGEY_DOPE.
        let state = Arc::new(MockState::new(vec![Ok(RecognitionOutcome::Intent {
            id: "COMMS.AWACS_BOGEY_DOPE".to_string(),
            confidence: 0.92,
            raw_text: "overlord bogey dope".to_string(),
        })]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_universal_test_catalog();
        let (fallback_tx, mut fallback_rx) = mpsc::channel(4);
        let grammar_manager = make_grammar_manager(catalog.clone());
        let mut orchestrator =
            RecognitionOrchestrator::new(catalog, backend, fallback_tx, grammar_manager);

        orchestrator
            .on_ptt_start_universal(RecipientClass::ATC)
            .expect("universal session should start");
        orchestrator.on_audio_chunk_24k(&[0i16; 48]);

        let result = orchestrator.on_ptt_release();
        assert!(matches!(
            result,
            RecognitionResult::DispatchedStructured {
                ref intent_id, resolved_class, ..
            } if *intent_id == "COMMS.AWACS_BOGEY_DOPE".to_string() && resolved_class == RecipientClass::AWACS
        ));
        assert!(fallback_rx.try_recv().is_err());
    }

    #[test]
    fn universal_mode_no_match_sends_fallback() {
        // Transcript that does not match any catalog phrase → fallback.
        let state = Arc::new(MockState::new(vec![Ok(RecognitionOutcome::Intent {
            id: "".to_string(),
            confidence: 0.5,
            raw_text: "awacs completely unknown phrase xyz".to_string(),
        })]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_universal_test_catalog();
        let (fallback_tx, mut fallback_rx) = mpsc::channel(4);
        let grammar_manager = make_grammar_manager(catalog.clone());
        let mut orchestrator =
            RecognitionOrchestrator::new(catalog, backend, fallback_tx, grammar_manager);

        orchestrator
            .on_ptt_start_universal(RecipientClass::AWACS)
            .expect("session should start");
        orchestrator.on_audio_chunk_24k(&[1i16; 48]);

        let result = orchestrator.on_ptt_release();
        assert_eq!(result, RecognitionResult::Fallback);
        assert!(fallback_rx.try_recv().is_ok(), "fallback should be enqueued");
    }

    #[test]
    fn universal_mode_falls_back_to_session_class_when_no_recipient_token() {
        // Transcript starts without a known recipient — falls back to session class (ATC).
        // "request takeoff" matches ATC catalog directly.
        let state = Arc::new(MockState::new(vec![Ok(RecognitionOutcome::Intent {
            id: "COMMS.ATC_REQUEST_TAKEOFF".to_string(),
            confidence: 0.90,
            raw_text: "request takeoff".to_string(),
        })]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_universal_test_catalog();
        let (fallback_tx, mut fallback_rx) = mpsc::channel(4);
        let grammar_manager = make_grammar_manager(catalog.clone());
        let mut orchestrator =
            RecognitionOrchestrator::new(catalog, backend, fallback_tx, grammar_manager);

        orchestrator
            .on_ptt_start_universal(RecipientClass::ATC)
            .expect("session should start");
        orchestrator.on_audio_chunk_24k(&[0i16; 48]);

        let result = orchestrator.on_ptt_release();
        // "request takeoff" with no recipient prefix — resolves as ATC via fallback class.
        assert!(matches!(
            result,
            RecognitionResult::DispatchedStructured {
                ref intent_id, resolved_class, ..
            } if *intent_id == "COMMS.ATC_REQUEST_TAKEOFF".to_string() && resolved_class == RecipientClass::ATC
        ));
        assert!(fallback_rx.try_recv().is_err());
    }

    #[test]
    fn non_universal_mode_unchanged_after_integration() {
        // Regression: standard on_ptt_start still works as before.
        let state = Arc::new(MockState::new(vec![Ok(RecognitionOutcome::Intent {
            id: "COMMS.ATC_REQUEST_TAKEOFF".to_string(),
            confidence: 0.95,
            raw_text: "request takeoff".to_string(),
        })]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_universal_test_catalog();
        let (fallback_tx, mut fallback_rx) = mpsc::channel(4);
        let grammar_manager = make_grammar_manager(catalog.clone());
        let mut orchestrator =
            RecognitionOrchestrator::new(catalog, backend, fallback_tx, grammar_manager);

        orchestrator
            .on_ptt_start(
                RecipientClass::ATC,
                "[\"request takeoff\",\"[unk]\"]".to_string(),
            )
            .expect("session should start");
        orchestrator.on_audio_chunk_24k(&[0i16; 48]);

        let result = orchestrator.on_ptt_release();
        assert!(
            matches!(
                &result,
                RecognitionResult::Dispatched { intent_id, .. }
                    if intent_id == "COMMS.ATC_REQUEST_TAKEOFF"
            ),
            "expected Dispatched(COMMS.ATC_REQUEST_TAKEOFF), got: {result:?}"
        );
        assert!(fallback_rx.try_recv().is_err());
    }

    #[test]
    fn universal_mode_greedy_stem_strips_appendix_words() {
        // "awacs request picture with extra words" — greedy stem should find
        // "request picture" by progressively dropping trailing words.
        let state = Arc::new(MockState::new(vec![Ok(RecognitionOutcome::Intent {
            id: "COMMS.AWACS_PICTURE".to_string(),
            confidence: 0.88,
            raw_text: "awacs request picture with extra words".to_string(),
        })]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_universal_test_catalog();
        let (fallback_tx, mut fallback_rx) = mpsc::channel(4);
        let grammar_manager = make_grammar_manager(catalog.clone());
        let mut orchestrator =
            RecognitionOrchestrator::new(catalog, backend, fallback_tx, grammar_manager);

        orchestrator
            .on_ptt_start_universal(RecipientClass::ATC)
            .expect("session should start");
        orchestrator.on_audio_chunk_24k(&[0i16; 48]);

        let result = orchestrator.on_ptt_release();
        assert!(matches!(
            result,
            RecognitionResult::DispatchedStructured {
                ref intent_id, resolved_class, ..
            } if *intent_id == "COMMS.AWACS_PICTURE".to_string() && resolved_class == RecipientClass::AWACS
        ));
        assert!(fallback_rx.try_recv().is_err());
    }

    // ------------------------------------------------------------------
    // Intent Testing Panel feature tests
    // ------------------------------------------------------------------

    #[test]
    fn test_agent_fallback_enabled_default() {
        // A new orchestrator should have agent_fallback_enabled = true by default.
        // When Unknown outcome occurs, fallback IS sent.
        let state = Arc::new(MockState::new(vec![Ok(RecognitionOutcome::Unknown {
            raw_text: "garbled".to_string(),
        })]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_test_catalog();
        let (fallback_tx, mut fallback_rx) = mpsc::channel::<FallbackRequest>(4);

        let mut orchestrator = make_orchestrator(catalog, backend, fallback_tx);
        orchestrator
            .on_ptt_start(RecipientClass::ATC, "[\"request takeoff\",\"[unk]\"]".to_string())
            .expect("session should start");
        orchestrator.on_audio_chunk_24k(&[1, 2, 3, 4]);

        let result = orchestrator.on_ptt_release();
        assert_eq!(result, RecognitionResult::Fallback);
        assert!(
            fallback_rx.try_recv().is_ok(),
            "fallback should be sent when agent_fallback_enabled defaults to true"
        );
    }

    #[test]
    fn test_agent_fallback_disabled_suppresses_fallback() {
        // When agent_fallback_enabled is set to false, Unknown outcome
        // should NOT enqueue a fallback request.
        let state = Arc::new(MockState::new(vec![Ok(RecognitionOutcome::Unknown {
            raw_text: "garbled".to_string(),
        })]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_test_catalog();
        let (fallback_tx, mut fallback_rx) = mpsc::channel::<FallbackRequest>(4);

        let mut orchestrator = make_orchestrator(catalog, backend, fallback_tx);
        orchestrator.set_agent_fallback_enabled(false);

        orchestrator
            .on_ptt_start(RecipientClass::ATC, "[\"request takeoff\",\"[unk]\"]".to_string())
            .expect("session should start");
        orchestrator.on_audio_chunk_24k(&[1, 2, 3, 4]);

        let result = orchestrator.on_ptt_release();
        assert_eq!(result, RecognitionResult::Fallback);
        assert!(
            fallback_rx.try_recv().is_err(),
            "fallback channel should be EMPTY when agent_fallback_enabled is false"
        );
    }

    #[test]
    fn test_last_partial_text_stored() {
        // When the backend returns a partial result, last_partial_text()
        // should return that text.
        let state = Arc::new(MockState::new(vec![Ok(RecognitionOutcome::Unknown {
            raw_text: "some text".to_string(),
        })]));
        state
            .partial_results
            .lock()
            .unwrap()
            .push_back("hello partial".to_string());

        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_test_catalog();
        let (fallback_tx, _fallback_rx) = mpsc::channel::<FallbackRequest>(4);

        let mut orchestrator = make_orchestrator(catalog, backend, fallback_tx);
        orchestrator
            .on_ptt_start(RecipientClass::ATC, "[\"request takeoff\",\"[unk]\"]".to_string())
            .expect("session should start");

        // Push enough audio to trigger a partial poll (4 resampled chunks).
        // Each call produces one 16kHz chunk; need >= 4 to trigger check_partial_result().
        for _ in 0..4 {
            orchestrator.on_audio_chunk_24k(&[0i16; 960]);
        }

        assert_eq!(
            orchestrator.last_partial_text(),
            Some("hello partial"),
            "last_partial_text should store the partial result from the backend"
        );
    }

    #[test]
    fn test_last_partial_text_reset_on_new_session() {
        // last_partial_text should be None after starting a new session.
        let state = Arc::new(MockState::new(vec![
            Ok(RecognitionOutcome::Unknown {
                raw_text: "a".to_string(),
            }),
            Ok(RecognitionOutcome::Unknown {
                raw_text: "b".to_string(),
            }),
        ]));
        state
            .partial_results
            .lock()
            .unwrap()
            .push_back("partial text".to_string());

        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_test_catalog();
        let (fallback_tx, _fallback_rx) = mpsc::channel::<FallbackRequest>(4);

        let mut orchestrator = make_orchestrator(catalog, backend, fallback_tx);

        // First session: trigger partial (need 4 chunks to trigger check_partial_result)
        orchestrator
            .on_ptt_start(RecipientClass::ATC, "[\"request takeoff\",\"[unk]\"]".to_string())
            .expect("session should start");
        for _ in 0..4 {
            orchestrator.on_audio_chunk_24k(&[0i16; 960]);
        }
        assert!(orchestrator.last_partial_text().is_some());

        // Start a new session — last_partial_text should be reset
        orchestrator
            .on_ptt_start(RecipientClass::ATC, "[\"request takeoff\",\"[unk]\"]".to_string())
            .expect("second session should start");
        assert!(
            orchestrator.last_partial_text().is_none(),
            "last_partial_text should be None after starting a new session"
        );
    }

    #[test]
    fn test_dispatched_includes_raw_transcript() {
        // RecognitionResult::Dispatched should include both intent_id and raw_transcript.
        let state = Arc::new(MockState::new(vec![Ok(RecognitionOutcome::Intent {
            id: "COMMS.ATC_REQUEST_TAKEOFF".to_string(),
            confidence: 0.95,
            raw_text: "request takeoff".to_string(),
        })]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_test_catalog();
        let (fallback_tx, _fallback_rx) = mpsc::channel::<FallbackRequest>(4);

        let mut orchestrator = make_orchestrator(catalog, backend, fallback_tx);
        orchestrator
            .on_ptt_start(
                RecipientClass::ATC,
                "[\"request takeoff\",\"[unk]\"]".to_string(),
            )
            .expect("session should start");
        orchestrator.on_audio_chunk_24k(&[0i16; 48]);

        let result = orchestrator.on_ptt_release();
        match result {
            RecognitionResult::Dispatched {
                intent_id,
                raw_transcript,
            } => {
                assert_eq!(intent_id, "COMMS.ATC_REQUEST_TAKEOFF");
                assert_eq!(raw_transcript, "request takeoff");
            }
            other => panic!(
                "expected RecognitionResult::Dispatched with intent_id and raw_transcript, got: {other:?}"
            ),
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn async_api_dispatches_resolved_intent() {
        let state = Arc::new(MockState::new(vec![Ok(RecognitionOutcome::Intent {
            id: "ignored-by-orchestrator".to_string(),
            confidence: 0.99,
            raw_text: "request takeoff".to_string(),
        })]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_test_catalog();
        let (fallback_tx, mut fallback_rx) = mpsc::channel::<FallbackRequest>(4);

        let mut orchestrator = make_orchestrator(catalog, backend, fallback_tx);
        orchestrator
            .on_ptt_start_async(
                RecipientClass::ATC,
                "[\"request takeoff\",\"[unk]\"]".to_string(),
            )
            .await
            .expect("session should start");
        orchestrator.on_audio_chunk_24k_async(&[0_i16; 960]).await;

        let result = orchestrator.on_ptt_release_async().await;
        assert!(
            matches!(
                &result,
                RecognitionResult::Dispatched { intent_id, .. }
                    if intent_id == "COMMS.ATC_REQUEST_TAKEOFF"
            ),
            "expected async API to dispatch resolved intent, got: {result:?}"
        );
        assert!(fallback_rx.try_recv().is_err(), "fallback should stay empty");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn async_ptt_start_replaces_prior_session_cleanly() {
        let state = Arc::new(MockState::new(vec![
            Ok(RecognitionOutcome::Unknown {
                raw_text: "stale".to_string(),
            }),
            Ok(RecognitionOutcome::Unknown {
                raw_text: "current".to_string(),
            }),
        ]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_test_catalog();
        let (fallback_tx, _fallback_rx) = mpsc::channel::<FallbackRequest>(4);

        let mut orchestrator = make_orchestrator(catalog, backend, fallback_tx);

        orchestrator
            .on_ptt_start_async(RecipientClass::ATC, "[\"request takeoff\",\"[unk]\"]".to_string())
            .await
            .expect("first session should start");
        orchestrator
            .on_ptt_start_async(RecipientClass::ATC, "[\"request takeoff\",\"[unk]\"]".to_string())
            .await
            .expect("second session should start");

        let calls = state.end_calls.lock().unwrap();
        assert_eq!(calls.len(), 1, "stale session should be ended once");
    }

    // ------------------------------------------------------------------
    // greedy_stem_match guard tests
    // ------------------------------------------------------------------

    /// Catalog with a single-word phrase "request" and a two-word phrase
    /// "request takeoff" for ATC, to probe the min-word guard.
    fn load_greedy_stem_guard_catalog() -> Arc<IntentCatalog> {
        let dir = unique_test_dir();
        fs::create_dir_all(&dir).expect("create temp intent dir");
        fs::write(
            dir.join("atc.json"),
            r#"{
  "recipient_class": "ATC",
  "intents": [
    {
      "id": "COMMS.ATC_REQUEST",
      "description": "request (single word)",
      "phrases": ["request"],
      "vaicom_slug": null
    },
    {
      "id": "COMMS.ATC_REQUEST_TAKEOFF",
      "description": "request takeoff",
      "phrases": ["request takeoff"],
      "vaicom_slug": "wMsgLeaderRequestTakeOff"
    }
  ]
}"#,
        )
        .expect("write atc.json");
        let catalog = IntentCatalog::load(&dir).expect("load greedy stem guard catalog");
        let _ = fs::remove_dir_all(&dir);
        Arc::new(catalog)
    }

    #[test]
    fn greedy_stem_multi_word_phrase_matches_stem_not_single_word() {
        // "request takeoff extra" should match "request takeoff" via greedy
        // stem (dropping "extra"), NOT fall through to the single-word "request".
        let state = Arc::new(MockState::new(vec![Ok(RecognitionOutcome::Intent {
            id: "COMMS.ATC_REQUEST_TAKEOFF".to_string(),
            confidence: 0.85,
            raw_text: "atc request takeoff extra".to_string(),
        })]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_greedy_stem_guard_catalog();
        let (fallback_tx, mut fallback_rx) = mpsc::channel(4);
        let grammar_manager = make_grammar_manager(catalog.clone());
        let mut orchestrator =
            RecognitionOrchestrator::new(catalog, backend, fallback_tx, grammar_manager);

        orchestrator
            .on_ptt_start_universal(RecipientClass::ATC)
            .expect("universal session should start");
        orchestrator.on_audio_chunk_24k(&[0i16; 48]);

        let result = orchestrator.on_ptt_release();
        // Should resolve to the two-word phrase, not the single-word "request".
        assert!(
            matches!(
                &result,
                RecognitionResult::DispatchedStructured { intent_id, .. }
                    if intent_id == "COMMS.ATC_REQUEST_TAKEOFF"
            ),
            "expected COMMS.ATC_REQUEST_TAKEOFF (two-word stem), got: {result:?}"
        );
        assert!(fallback_rx.try_recv().is_err());
    }

    #[test]
    fn greedy_stem_single_word_phrase_matches_exactly() {
        // A transcript that is exactly one word matching a catalog phrase should
        // still resolve (single-word exact match path).
        let state = Arc::new(MockState::new(vec![Ok(RecognitionOutcome::Intent {
            id: "COMMS.ATC_REQUEST".to_string(),
            confidence: 0.90,
            raw_text: "atc request".to_string(),
        })]));
        let backend: Box<dyn RecognizerBackend> = Box::new(MockBackend {
            state: state.clone(),
        });
        let catalog = load_greedy_stem_guard_catalog();
        let (fallback_tx, mut fallback_rx) = mpsc::channel(4);
        let grammar_manager = make_grammar_manager(catalog.clone());
        let mut orchestrator =
            RecognitionOrchestrator::new(catalog, backend, fallback_tx, grammar_manager);

        orchestrator
            .on_ptt_start_universal(RecipientClass::ATC)
            .expect("universal session should start");
        orchestrator.on_audio_chunk_24k(&[0i16; 48]);

        let result = orchestrator.on_ptt_release();
        // The command body after stripping the "atc" recipient token is "request"
        // (single word). The exact-match fallback path should still resolve it.
        assert!(
            matches!(
                &result,
                RecognitionResult::DispatchedStructured { intent_id, .. }
                    if intent_id == "COMMS.ATC_REQUEST"
            ),
            "expected COMMS.ATC_REQUEST (single-word exact match), got: {result:?}"
        );
        assert!(fallback_rx.try_recv().is_err());
    }
}
