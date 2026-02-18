# Vosk TTS Fixture Testing

Lessons learned building end-to-end speech recognition tests:
WAV audio (TTS) → Vosk recognizer → grammar-constrained phrase match → intent dispatch.

## TTS Engine Selection

**espeak-ng produces poor audio for Vosk's small model.** Short phrases like
"request takeoff", "abort refuel", "bombs away", and "ground power on" consistently
fail recognition — Vosk returns `[unk]` or misrecognizes them as unrelated phrases
(e.g., "bombs away" → "rope", "ground power on" → matched to POWER_OFF).

**Windows SAPI (`System.Speech`) is dramatically better.** The same short phrases
that failed with espeak-ng pass reliably with SAPI's `Microsoft David Desktop` voice.
Even 2-word brevity codes like "tomcat ball" and "bogey dope" recognize correctly.

### Why espeak-ng Fails

espeak-ng is a formant synthesizer — it generates speech from mathematical models
rather than concatenating recorded audio. The resulting audio has unnatural spectral
characteristics that confuse Vosk's small acoustic model, especially on short
utterances where there isn't enough context for the language model to compensate.

SAPI uses concatenative synthesis (diphone/unit selection) from recorded speech,
producing audio much closer to the human speech the Vosk model was trained on.

## Grammar-Constrained Recognition

Vosk supports grammar mode (`new_with_grammar`) which restricts the recognizer to
a fixed vocabulary. The system uses per-recipient-class grammars — when the pilot
keys the radio to talk to ATC, only ATC phrases are in the grammar.

This is critical for short phrases: "ball" alone would be ambiguous in a full
vocabulary, but within the Carrier grammar it maps unambiguously to `COMMS.BALL_CALL`.

### Vocabulary Gaps

The small Vosk model's vocabulary doesn't include some domain terms. Vosk logs
these as warnings:

```
WARNING: Ignoring word missing in vocabulary: 'precontact'
WARNING: Ignoring word missing in vocabulary: 'chocks'
WARNING: Ignoring word missing in vocabulary: 'steerpoint'
```

Phrases containing out-of-vocabulary words will never be recognized by the local
engine and fall through to the cloud fallback (Agent Service / xAI Grok).

## WAV Format Requirements

The orchestrator accepts 24 kHz audio (matching the capture pipeline) and internally
resamples to 16 kHz for Vosk via `AudioDualBuffer`. Test fixtures must be:

- **24,000 Hz** sample rate (not 16 kHz — the orchestrator handles resampling)
- **Mono** (single channel)
- **16-bit signed PCM** (little-endian)
- **Standard 44-byte RIFF/WAV header**

The `generate_phrases.ps1` script outputs this format directly via SAPI's
`SpeechAudioFormatInfo(24000, Sixteen, Mono)` — no sox resampling step needed.

## Test Architecture

Each WAV test follows the production audio pipeline exactly:

```
load_wav_fixture(name)           → raw i16 samples at 24 kHz
orchestrator.on_ptt_start(class) → creates Vosk session with class grammar
orchestrator.on_audio_chunk_24k  → AudioDualBuffer resamples → Vosk
orchestrator.on_ptt_release()    → Vosk final_result → resolve_phrase → intent ID
```

Tests do NOT use `#[ignore]`. They gracefully skip (return early) if the Vosk model
directory doesn't exist on disk, via `resolve_vosk_model_path()` which defaults to
`third_party/vosk-model-small-en-us-0.15`.

## Phrase Selection Guidelines

When choosing test phrases for fixture-based Vosk tests:

1. **Prefer 3+ word phrases** — more acoustic context helps the small model
2. **Avoid minimal-pair phrases** — "power on" vs "power off" can confuse the model
3. **Use common English words** — domain jargon may be out of vocabulary
4. **Test across all recipient classes** — grammar constraints affect recognition
5. **With SAPI, 2-word phrases work** — "tomcat ball", "bogey dope", "break right"
   all pass reliably; espeak-ng struggles with these
