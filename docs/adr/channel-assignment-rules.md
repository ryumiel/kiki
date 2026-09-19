# ADR-006: Channel Assignment Rules

## Context

The PTT subsystem routes pilot speech to the correct recipient (radio station, intercom, or system AI agent) based on which TX slot the pilot presses. The channel resolution logic is the normative source of truth for how TX slots map to VAICOM radio frequencies and ultimately to recipients.

---

## Decision

Channel resolution follows a deterministic, rule-based pipeline:

```
PttTxSlot → VAICOM radio index → frequency (MHz) → RecipientRegistry scan → PttChannelContext
```

TX4 (SystemAgent) bypasses the radio/frequency steps entirely.

---

### Rules

### Rule 1: TX Slot Resolution

Each TX slot maps to a fixed VAICOM radio index:

| TX Slot | Radio Index | Notes |
|---------|-------------|-------|
| TX1     | 0           | Primary radio (typically UHF) |
| TX2     | 1           | Secondary radio (typically VHF) |
| TX3     | 2           | Tertiary radio (typically ICS/intercom) |
| TX4     | —           | No radio lookup; always SystemAgent |

**MUST**: TX4 MUST NOT query VaicomRadioState. It produces a `PttChannelContext` with `recipient_type: RecipientType::SystemAgent` and all optional fields set to `None`.

**MUST**: TX1, TX2, and TX3 MUST look up their radio index from `VaicomRadioState`. If the radio is absent (index out of range), `radio_name` and `frequency_mhz` MUST be `None`.

---

### Rule 2: Frequency Normalization

VAICOM may report frequencies in either Hz (e.g. `265000000.0`) or MHz (e.g. `265.0`).

**MUST**: Any raw frequency value greater than `100,000.0` MUST be divided by `1,000,000.0` to convert to MHz. Values at or below `100,000.0` are treated as already in MHz.

```
normalize(f) = f / 1_000_000  if f > 100_000
             = f               otherwise
```

This normalization is applied to both the radio state frequency (before registry scan) and to each recipient's stored frequency (during comparison).

---

### Rule 3: Frequency Matching (Recipient Registry Scan)

After normalization, the resolved frequency is compared against all entries in the `RecipientRegistry`.

**MUST**: A recipient matches if and only if:
```
|recipient.freq_mhz - target_mhz| < FREQ_TOLERANCE_MHZ
```

where `FREQ_TOLERANCE_MHZ = 0.05` MHz.

**MUST**: The registry is scanned in iteration order of `iter_by_category()`. The **first** match wins; no priority ordering beyond iteration order is defined.

**MUST**: If no recipient matches (or `frequency_mhz` is `None`), `recipient` and `recipient_category` MUST both be `None`.

---

### Rule 4: Recipient Types

`RecipientType` determines the semantic role of a resolved channel:

| Variant | Assigned when |
|---------|---------------|
| `RecipientType::Radio` | TX1, TX2, or TX3 (regardless of whether a recipient was found) |
| `RecipientType::SystemAgent` | TX4 only |
| `RecipientType::Ics` | Reserved; not assigned by `resolve_channel_context()` currently |

**NOTE**: `RecipientType::Ics` exists in the enum for future intercom-aware routing but is not emitted by the current implementation.

---

### Rule 5: Listener Semantics (`has_listener`)

`has_listener` determines whether a resolved channel will be heard by anyone.

**MUST**:
- `RecipientType::SystemAgent` → **always** `true` (system agent is always listening)
- `RecipientType::Radio` or `RecipientType::Ics` → `true` **if and only if** `recipient.is_some()`

```
has_listener(ctx) = true                       if ctx.recipient_type == SystemAgent
                  = ctx.recipient.is_some()    if ctx.recipient_type == Radio | Ics
```

A TX3 channel that resolves to a radio with no matching recipient (e.g. intercom on frequency 0.0 MHz with no registry entry) returns `false`.

---

### Output Structure

`resolve_channel_context()` returns a `PttChannelContext`:

```rust
pub struct PttChannelContext {
    pub channel: PttTxSlot,
    pub radio_name: Option<String>,       // None for TX4 or missing radio
    pub frequency_mhz: Option<f64>,       // Normalized to MHz; None for TX4 or missing radio
    pub recipient: Option<String>,        // Callsign; None if no freq match
    pub recipient_category: Option<String>, // Registry category; None if no freq match
    pub recipient_type: RecipientType,    // Radio for TX1-3, SystemAgent for TX4
}
```

---

## Rationale

The deterministic pipeline makes radio routing predictable while preserving the
SystemAgent bypass and explicit handling for missing data.

## Rejected alternatives

No rejected alternatives were recorded in the source decision; this migration
does not infer any.

## Consequences

- **Positive**: Deterministic, testable mapping from physical PTT press to radio recipient.
- **Positive**: Hz/MHz ambiguity from VAICOM is handled in one place (`normalize_freq_to_mhz`), not scattered.
- **Positive**: TX4/SystemAgent path is unconditional — no radio misconfiguration can break AI dispatch.
- **Limitation**: `RecipientType::Ics` is not yet emitted; intercom-aware listener logic lives upstream of this module.
- **Limitation**: Scan order determines match priority when multiple recipients share a frequency; no explicit priority mechanism exists.

---

## Decision history

- 2026-03-01 — created — [commit 28d4867](https://github.com/ryumiel/kiki/commit/28d4867)
- 2026-09-19 — Restructured this record into the AFDS decision-record format — preserve its decision and history under the current documentation standard — [commit 6ff8113](https://github.com/ryumiel/kiki/commit/6ff8113ab8a5aad887245bf23a9cb1b573fdf136)
- 2026-09-19 — renamed from `adr-006-channel-assignment-rules.md` — [migration commit 5b82bef](https://github.com/ryumiel/kiki/commit/5b82befc7a50c5b0e2629ac392c0fe0383843baf)

## Related

- [`crates/kiki-runtime/src/ptt/channel.rs`](../../crates/kiki-runtime/src/ptt/channel.rs)
- [`crates/kiki-runtime/src/ptt/handler.rs`](../../crates/kiki-runtime/src/ptt/handler.rs)
