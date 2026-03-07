# Context Knowledge Base

This directory contains narrowly scoped deep dives for Kiki. Use these notes when code, module docs, and canonical docs still leave a tricky topic unclear.

These files are supporting context, not canonical architecture, ADR, or contract sources. Historical postmortems and run-specific analysis belong in [docs/archive/](../docs/archive/README.md), not here.

## Topic Files

| File | Focus |
|------|-------|
| [audio-pipeline-analysis.md](audio-pipeline-analysis.md) | End-to-end audio pipeline architecture strengths, risks, and design tradeoffs. |
| [audio-pipeline-flow.md](audio-pipeline-flow.md) | Hop-by-hop audio instrumentation and observability through the speech path. |
| [callsign-numbered-prefix-normalization.md](callsign-numbered-prefix-normalization.md) | Numbered callsign parsing, normalization rules, and ambiguity handling. |
| [checklist-state-machine.md](checklist-state-machine.md) | Checklist lifecycle states, telemetry gating, and failure modes. |
| [dcs-bios-address-validation.md](dcs-bios-address-validation.md) | Address-truth validation findings and reset semantics for DCS-BIOS ingestion. |
| [dynamic-radio-session-grammar.md](dynamic-radio-session-grammar.md) | Live radio-session grammar composition and ambiguity control. |
| [latency-pipeline-research.md](latency-pipeline-research.md) | PTT-to-dispatch latency instrumentation points, current metrics, and tracing options. |
| [polyphase-resampler.md](polyphase-resampler.md) | Polyphase FIR resampler design, coefficients, and edge cases. |
| [ptt-audio-concurrency.md](ptt-audio-concurrency.md) | PTT/audio concurrency redesign, deadlock avoidance, and session ordering guarantees. |
| [routing-category.md](routing-category.md) | `RoutingCategory` ownership, mapping responsibilities, and enum-boundary rationale. |
| [speech-vad-and-session-timeout.md](speech-vad-and-session-timeout.md) | VAD thresholds, hangover behavior, and speech-session timeout semantics. |
| [vaicom-chunk-parsing.md](vaicom-chunk-parsing.md) | VAICOM chunk parsing quirks, normalization rules, and protocol boundaries. |
| [voice-grading.md](voice-grading.md) | Voice grading rubric, slot expectations, and blocked-reason summary. |
| [vosk-tts-fixture-testing.md](vosk-tts-fixture-testing.md) | Speech-fixture testing methodology, TTS engine tradeoffs, and vocabulary gaps. |
