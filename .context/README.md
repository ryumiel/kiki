# Context

This directory is a retiring repo-local cleanup area. It is closed to new
entries and should disappear over time rather than remain a durable
documentation bucket.

Do not add new files here. When touching an existing file, move its durable
content into the owning docs and then delete the legacy note:

- module-owned algorithms, invariants, and implementation constraints → module docs
- cross-module tricky behavior and boundaries → [docs/arch/](../docs/arch/)
- external-system quirks we do not own → [docs/knowledge/README.md](../docs/knowledge/README.md)
- harness and environment assumptions → [docs/harness/external-harness-boundary.md](../docs/harness/external-harness-boundary.md)

If a note has no durable value after extraction, delete it outright.

## Topic Files

| File | Focus |
|------|-------|
| [audio-pipeline-analysis.md](audio-pipeline-analysis.md) | End-to-end audio pipeline architecture strengths, risks, and design tradeoffs. |
| [audio-backpressure.md](audio-backpressure.md) | Buffering, drop points, and failure propagation across the dual-path speech pipeline. |
| [audio-pipeline-flow.md](audio-pipeline-flow.md) | Hop-by-hop audio instrumentation and observability through the speech path. |
| [callsign-numbered-prefix-normalization.md](callsign-numbered-prefix-normalization.md) | Numbered callsign parsing, normalization rules, and ambiguity handling. |
| [dcs-bios-address-validation.md](dcs-bios-address-validation.md) | Address-truth validation findings and reset semantics for DCS-BIOS ingestion. |
| [dynamic-radio-session-grammar.md](dynamic-radio-session-grammar.md) | Live radio-session grammar composition and ambiguity control. |
| [polyphase-resampler.md](polyphase-resampler.md) | Polyphase FIR resampler design, coefficients, and edge cases. |
| [ptt-audio-concurrency.md](ptt-audio-concurrency.md) | PTT/audio concurrency redesign, deadlock avoidance, and session ordering guarantees. |
| [routing-category.md](routing-category.md) | `RoutingCategory` ownership, mapping responsibilities, and enum-boundary rationale. |
| [speech-latency-instrumentation.md](speech-latency-instrumentation.md) | PTT-to-dispatch latency boundaries, existing metrics, and low-rot instrumentation points. |
| [speech-vad-and-session-timeout.md](speech-vad-and-session-timeout.md) | VAD thresholds, hangover behavior, and speech-session timeout semantics. |
| [vaicom-chunk-parsing.md](vaicom-chunk-parsing.md) | VAICOM chunk parsing quirks, normalization rules, and protocol boundaries. |
| [vosk-tts-fixture-testing.md](vosk-tts-fixture-testing.md) | Speech-fixture testing methodology, TTS engine tradeoffs, and vocabulary gaps. |
