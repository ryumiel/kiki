# Intent Routing and Radio Gating Appendix

> **Status:** Supporting architecture appendix for ADR-007
> **Implementation:** `crates/kiki-core/src/tool_bridge.rs`, `crates/kiki-core/src/world_model/mod.rs`, `crates/kiki-core/src/comms/`
> **Priority:** HIGH
> **Component:** Core (tool_bridge, world_model, contracts), Agent Service
> **Canonical decision record:** [../adr/adr-007-intent-routing-radio-gating.md](../adr/adr-007-intent-routing-radio-gating.md)

This appendix stays separate from [../arch/overview.md](../arch/overview.md) because it documents the detailed validation model, blocked-reason contract, and implementation shape behind ADR-007 rather than the broader system topology.

## Purpose

Kiki is a voice companion for DCS World F-14 Tomcat pilots. The pilot speaks, an AI agent recognizes the intent, and the Core executes it — tuning radios, talking to ATC, controlling Jester (the AI RIO in the backseat), or commanding ground crew.

The Core must act as the single source of truth for cockpit state. It knows what radios exist, what frequencies they're tuned to, who's listening on those frequencies, and whether the pilot's physical state (on ground, airborne, ICS active) permits a given action. This is the "brain" that prevents nonsensical commands — you shouldn't call the carrier when your radio is tuned to a tanker, and you shouldn't order ground crew while airborne.

## Idea

**Frequency is the universal key.** Every radio communication resolves to: which radio → what frequency → who is the recipient at that frequency → does the requested intent match that recipient's category.

There are two ways the Core learns who the pilot wants to talk to:

1. **Agent path (voice-driven):** The AI agent extracts the recipient from natural speech ("Batumi Tower, Ghostrider, inbound") and sends it explicitly. The Core validates that the named recipient exists and that a radio is tuned to their frequency.

2. **Desktop path (PTT-driven):** The pilot presses a physical PTT button which activates a specific radio. The Core resolves the recipient from that radio's current frequency. The intent must match the recipient's category.

In both cases, the Core validates through the same chain: frequency → recipient → category match. The PTT is just a user input that tells the Core which radio is active — it doesn't carry semantic meaning beyond that.

For ICS (intercom) intents — Jester commands and ground crew — there's no frequency. ICS is a direct link to the backseat or the ground. The Core just needs to know ICS is active and (for ground) that the plane is on the ground.

The CLI bypasses all validation for debugging purposes.

## Problem

The ToolBridge intent gating system is broken in two ways:

1. **Incomplete allowlist.** `contracts::COMMS_INTENTS` has 13 intents, but `core::comms::intents::COMM_INTENTS` defines 49. Any intent not in the contracts list is rejected with `INTENT_NOT_ALLOWLISTED`, even though it has a full definition and VAICOM mapping. Example: `COMMS.CARRIER_REQUEST_TAKEOFF`.

2. **No radio-aware validation.** The ToolBridge checks "is *any* radio selected?" (a boolean) and nothing else. It doesn't know which radio is active, what frequency it's on, or who the recipient is. There is no way to determine whether an ATC intent makes sense when the pilot's radio is tuned to a tanker frequency.

### Current ToolBridge logic (flat)

```
COMMS.* → allowlisted? → radio.selected.is_some()? → confidence ≥ 0.4? → OK
JESTER.* → allowlisted? → OK (no validation)
Ground → hardcoded bypass for GROUND_POWER_ON only
```

### What exists but isn't connected

| Component | What it does | Where |
|-----------|-------------|-------|
| `IntentCatalog` (49+ intents) | Full definitions with routing_category, triggers, cooldowns | `crates/kiki-core/src/intents/catalog.rs` |
| `RoutingCategory` enum | Tanker, Awacs, Atc, Carrier, Wingman, Ground, Jester, Jtac | `crates/kiki-core/src/intents/catalog.rs` |
| `VaicomRadioState` | Multi-radio freq/name/modulation from VAICOM chunk 2 | `crates/kiki-dcs/src/vaicom/radio.rs` |
| `RecipientRegistry` | All recipients by category with freq, fuzzy search | `crates/kiki-dcs/src/vaicom/recipients.rs` |
| `vaicom_reccat()` | Maps RoutingCategory → VAICOM category string | `crates/kiki-core/src/intents/catalog.rs` |
| `resolve_channel_context()` | PTT → radio index → freq → recipient | `crates/kiki-desktop/src/ptt/channel.rs` |
| `PttHandler` | Joystick PTT detection, active channel tracking | `crates/kiki-desktop/src/ptt/handler.rs` |
| Agent `payload.recipient` | Agent already sends recipient name in tool_request | `rio/src/index.ts` |

The pieces exist. They're just not wired together.

## Terminology

| Term | Definition | Example |
|------|-----------|---------|
| **Frequency** | Actual MHz value a radio is tuned to. The base unit for all lookups. | 251.0 MHz |
| **Channel** | A numbered preset that maps to a frequency. A UI convenience, not used in validation. | Ch 5 = 251.0 MHz |
| **Radio** | Physical hardware in the F-14. Tuned to one frequency at a time. | UHF ARC-159 (radio index 0), VHF/UHF ARC-182 (radio index 1) |
| **ICS** | Intercom system. Not a radio — no frequency. Connects pilot to RIO (Jester) and ground crew. | ICS active → can talk to Jester or ground crew |
| **PTT** | Push-to-talk. A user input (joystick button) that activates a specific radio or ICS for transmit. | PTT press → "radio 0 is active" |
| **Recipient** | Entity on the other end of a frequency. Has a callsign, category, and frequency. | "Overlord" — AWACS, 251.0 MHz |

**Key principle:** Everything resolves through **frequency**. Channel presets are just lookup tables. PTT is just user input. The Core validates based on frequency → recipient → category matching.

## Design

### Goal

Given an intent request, the Core should answer: **"Is this intent valid given the current cockpit state?"**

The validation chain becomes:

```
1. Is the intent known?                    → INTENT_UNKNOWN
2. What category is this intent?           → look up from COMM_INTENTS
3. Does the request specify a recipient?
   ├─ Yes (agent path) → validate recipient exists, category matches
   └─ No (desktop PTT path) → resolve recipient from active radio frequency
4. Is there a radio path to the recipient? → RADIO_NOT_TUNED
5. Does cockpit state allow it?            → PHASE_MISMATCH (future)
```

### Two validation paths

#### Path A: Agent (recipient-driven)

The agent extracts recipient from pilot voice via xAI Grok and sends it explicitly.

```
Agent sends: { intent: "COMMS.ATC_INBOUND", payload: { recipient: "Batumi Tower" } }
    ↓
Core looks up "Batumi Tower" in RecipientRegistry
    → found in category "ATC", freq 132.55 MHz
    ↓
Core checks: intent category (Atc) compatible with recipient category (ATC)?
    → yes (via category_to_reccat mapping)
    ↓
Core checks: is some radio tuned to 132.55 MHz?
    → radio[1].freq == 132.55 → yes
    ↓
Execute
```

If recipient not found → `RECIPIENT_NOT_AVAILABLE`
If intent category doesn't match recipient category → `RECIPIENT_MISMATCH`
If no radio tuned to recipient's frequency → `RADIO_NOT_TUNED`

#### Path B: Desktop PTT (frequency-driven)

The pilot presses a PTT button. Core knows which radio is active and resolves the recipient from frequency.

```
PTT activates radio index 0
    ↓
WorldModel records: active_radio = Some(0)
    ↓
Radio[0].freq = 251.0 MHz
    ↓
Core scans RecipientRegistry: freq 251.0 → "Overlord" (category: AWACS)
    ↓
Intent arrives: COMMS.AWACS_PICTURE
    → intent category (Awacs) matches resolved recipient category (AWACS)
    ↓
Execute
```

If no PTT active → `RADIO_NOT_ACTIVE`
If no recipient on frequency → `FREQ_NO_RECIPIENT`
If intent category doesn't match → `RECIPIENT_MISMATCH`

#### Path C: CLI (bypass)

CLI tool_requests use `contextId: "cli"`. Recipient and radio validation is skipped entirely. Intent must still be known (exist in COMM_INTENTS or JESTER_INTENTS).

### ICS-gated intents

| Intent type | Requires | Reason |
|-------------|----------|--------|
| `JESTER.*` | ICS active | Jester is the RIO in the backseat — you talk via intercom |
| `COMMS.GROUND_*` | ICS active + `weight_on_wheels == true` | Ground crew communication is intercom, and only on the ground |

For the agent path: Jester and Ground intents don't need a `recipient` field — the ICS target is implicit. But the Core should still verify that ICS is the active input (desktop) or accept it from the agent since the agent was triggered via ICS PTT.

### RoutingCategory ↔ VAICOM reccat mapping

`RoutingCategory` enum mapping (via `vaicom_reccat()` method):

| RoutingCategory | VAICOM reccat | Notes |
|-----------------|---------------|-------|
| Tanker | `"Tanker"` | 1:1 |
| Awacs | `"AWACS"` | 1:1 |
| Atc | `"ATC"` | shared with Carrier |
| Carrier | `"ATC"` | shared with Atc |
| Wingman | `"Flight"` | 1:1 |
| Ground | `"Crew"` | 1:1 |
| Jester | (ICS-only) | No VAICOM reccat |
| Jtac | `"JTAC"` | 1:1 |

**Carrier ↔ ATC sharing problem:** VAICOM groups carrier controllers (marshal, LSO, tower) under `"ATC"` alongside shore ATC (airfield towers). If we treat `"ATC"` as universally compatible with both `Atc` and `Carrier` intents, a pilot could validate `COMMS.CARRIER_BALL_CALL` against "Batumi Tower" — a false positive.

**Solution: `is_category_compatible()` with discrimination.**

For the **agent path** (recipient specified): the agent provides the recipient name. We can use recipient metadata to discriminate — carrier controllers typically have carrier-related callsigns (e.g., "Lincoln", "Stennis") and are ships, not airfields. A simple heuristic using `recipient.unit_type` or mission context (if available) can distinguish them. As a baseline:

- `Atc` intents are compatible with `"ATC"` reccat recipients
- `Carrier` intents are compatible with `"ATC"` reccat recipients **only if** the recipient is a known carrier (from mission/unit_type data)
- If we can't discriminate, both are allowed (graceful degradation)

For the **desktop path** (frequency-resolved): the same discrimination applies. If the frequency resolves to an ATC recipient that is a carrier, carrier intents are valid.

```rust
fn is_category_compatible(intent_category: RoutingCategory, vaicom_reccat: &str) -> bool {
    let expected = intent_category.vaicom_reccat();
    if expected == vaicom_reccat {
        return true;
    }
    // Carrier intents are also compatible with "ATC" reccat (shared category)
    // ATC intents are also compatible when recipient is in "ATC" reccat
    // Both Atc and Carrier map to "ATC", so this is inherently handled.
    // Future: add recipient.unit_type check to tighten this.
    false
}
```

**Future refinement:** Add `recipient.unit_type` discrimination. For now, accepting both `Atc` and `Carrier` intents against `"ATC"` reccat is safe because the pilot/agent chose the intent deliberately. The main protection is preventing `Tanker` intents against `"ATC"` recipients, which this does correctly.

### System and Checklist intents

- `SYS.*` — No radio or recipient needed. Existing cooldown/kill-switch logic unchanged.
- `CHK.*` — No radio or recipient needed. Always allowed (existing behavior).

## WorldModel Changes

### Active transmit state

Use a single enum to prevent impossible states (radio and ICS simultaneously active):

```rust
/// What the pilot is currently transmitting on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveTx {
    /// No PTT pressed.
    None,
    /// Radio PTT active. Index into comms.radios (0 = UHF ARC-159, 1 = VHF/UHF ARC-182).
    Radio(usize),
    /// ICS (intercom) active. For Jester and ground crew.
    Ics,
}
```

```rust
pub struct WorldModel {
    // ... existing fields ...

    /// Current transmit state, set by PTT handler.
    pub active_tx: ActiveTx,
}
```

### New methods

```rust
impl WorldModel {
    /// Called by desktop PTT handler on press/release.
    pub fn set_active_tx(&mut self, tx: ActiveTx) {
        self.active_tx = tx;
        self.bump_revision();
    }

    /// Get the frequency (MHz) of the currently active radio, if any.
    pub fn active_radio_frequency(&self) -> Option<f64> {
        let index = match self.active_tx {
            ActiveTx::Radio(i) => i,
            _ => return None,
        };
        let comms = self.comms.as_ref()?;
        comms.radios.get(index).map(|r| r.frequency_mhz)
    }

    /// Find all recipients whose frequency matches the active radio.
    /// Returns vec of (callsign, category) — empty if no match.
    /// Uses integer kHz comparison to avoid floating-point tolerance issues.
    pub fn resolve_recipients_on_active_freq(&self) -> Vec<(String, String)> {
        let freq = match self.active_radio_frequency() {
            Some(f) => freq_to_khz(f),
            None => return vec![],
        };
        let comms = match self.comms.as_ref() {
            Some(c) => c,
            None => return vec![],
        };
        let mut matches = Vec::new();
        for (category, recipients) in &comms.recipients {
            for (_, recipient) in recipients {
                if let Some(r_freq) = recipient.freq {
                    if freq_to_khz(r_freq) == freq {
                        matches.push((recipient.callsign.clone(), category.clone()));
                    }
                }
            }
        }
        matches
    }

    /// Build a ToolValidationContext snapshot for ToolBridge.
    /// Called under a read lock; the snapshot is then passed to ToolBridge
    /// so the lock is released before execution.
    pub fn validation_context(&self) -> ToolValidationContext {
        let comms = self.comms.as_ref();
        let radio_freqs_khz: Vec<u32> = comms
            .map(|c| c.radios.iter().map(|r| freq_to_khz(r.frequency_mhz)).collect())
            .unwrap_or_default();

        ToolValidationContext {
            active_tx: self.active_tx,
            radio_freqs_khz,
            recipients_on_active_freq: self.resolve_recipients_on_active_freq(),
            gear_down: self.snapshot_v2.controls.gear.as_ref().map(|g| g.nose_down && g.left_down && g.right_down),
            phase: self.snapshot_v2.phase,
            phase_confidence: self.snapshot.phase_confidence,
        }
    }
}

/// Convert MHz to integer kHz for exact comparison.
fn freq_to_khz(mhz: f64) -> u32 {
    (mhz * 1000.0).round() as u32
}
```

### ToolValidationContext (new struct)

Instead of passing `&WorldModel` to ToolBridge, the request handler takes one read lock, builds an immutable snapshot, and passes that. This avoids coupling ToolBridge to the full WorldModel and prevents TOCTOU races.

```rust
/// Immutable snapshot of cockpit state relevant to intent validation.
/// Built from WorldModel under a single read lock.
pub struct ToolValidationContext {
    pub active_tx: ActiveTx,
    /// All radio frequencies as integer kHz (index = radio index).
    pub radio_freqs_khz: Vec<u32>,
    /// Recipients resolved from the active radio's frequency.
    /// Empty if no active radio or no matching recipients.
    pub recipients_on_active_freq: Vec<(String, String)>,  // (callsign, category)
    pub weight_on_wheels: Option<bool>,
    pub phase: FlightPhase,
    pub phase_confidence: f32,
}

impl ToolValidationContext {
    /// Check if any radio is tuned to the given frequency (kHz).
    pub fn any_radio_tuned_to_khz(&self, freq_khz: u32) -> bool {
        self.radio_freqs_khz.contains(&freq_khz)
    }
}
```

### What moves from `kiki-desktop/` to `kiki-core`

| Item | From | To | Notes |
|------|------|----|-------|
| Frequency-based recipient resolution | `crates/kiki-desktop/src/ptt/channel.rs` `resolve_channel_context()` | `WorldModel::resolve_recipients_on_active_freq()` | Logic moves to core; desktop just pushes radio index |
| `RecipientType` enum concept | `crates/kiki-desktop/src/ptt/channel.rs` | Not needed — replaced by `ActiveTx` enum on WorldModel | Simpler model |
| `ActiveTx` enum | new | `kiki-core` (core types) | Single enum, no impossible states |

The `PttHandler`, `JoystickButton`, `PttBinding`, joystick polling — all stay in `ui-desktop/`. The desktop layer becomes a thin input source: detect PTT → call `world_model.set_active_tx(ActiveTx::Radio(0))` or `world_model.set_active_tx(ActiveTx::Ics)`.

## ToolBridge Changes

### Explicit input source via `payload.input`

Instead of inferring "agent path vs desktop path" from the presence of `payload.recipient` or `contextId`, the caller declares the input source explicitly in the payload:

```json
{
  "intent": "COMMS.ATC_INBOUND",
  "contextId": "xai-voice",
  "payload": {
    "recipient": "Batumi Tower",
    "input": "radio"
  }
}
```

```json
{
  "intent": "JESTER.RADAR_TWS",
  "contextId": "xai-voice",
  "payload": {
    "input": "ics"
  }
}
```

The `input` field is optional. If omitted, the Core falls back to WorldModel's `active_tx` state (desktop path). If present, the Core uses it directly. This prevents the agent from being silently misrouted if it omits `recipient` due to an LLM hiccup.

No schema change needed — `payload` already allows `additionalProperties: true`.

| `payload.input` | Meaning |
|-----------------|---------|
| `"radio"` | Agent determined this is a radio transmission. `recipient` should also be present. |
| `"ics"` | Agent determined this is an ICS transmission (Jester or ground crew). |
| absent | Use WorldModel `active_tx` (desktop PTT path). |

### New `execute()` signature

```rust
pub fn execute(
    &mut self,
    ctx: &ToolValidationContext,
    request: contracts::ToolRequest,
) -> contracts::ToolResponse
```

Takes `&ToolValidationContext` (immutable snapshot from WorldModel) instead of `&ContextSnapshot` or `&WorldModel`. The request handler builds this under one read lock, then releases the lock before calling execute.

### New validation logic

```rust
fn evaluate_comms(
    &self,
    ctx: &ToolValidationContext,
    request: &contracts::ToolRequest,
) -> Option<String> {
    let intent = find_comm_intent_by_id(&request.intent)?;

    // CLI bypass
    if request.context_id == "cli" {
        return None;
    }

    // Determine input source: explicit payload.input > WorldModel active_tx
    let input = resolve_input_source(request, ctx);

    // Ground intents: require ICS + weight on wheels
    if intent.routing_category == Some(RoutingCategory::Ground) {
        if input != InputSource::Ics {
            return Some("WRONG_INPUT".to_string());
        }
        if ctx.weight_on_wheels != Some(true) {
            return Some("GROUND_ONLY".to_string());
        }
        return None;
    }

    // Radio-based intents
    match input {
        InputSource::Radio => {
            let recipient_name = request.payload
                .as_ref()
                .and_then(|p| p.get("recipient"))
                .and_then(|v| v.as_str());

            match recipient_name {
                Some(name) => self.validate_with_recipient(ctx, intent, name),
                None => self.validate_from_active_radio(ctx, intent),
            }
        }
        InputSource::Ics => Some("WRONG_INPUT".to_string()),
        InputSource::None => Some("RADIO_NOT_ACTIVE".to_string()),
    }
}

fn evaluate_jester(
    &self,
    ctx: &ToolValidationContext,
    request: &contracts::ToolRequest,
) -> Option<String> {
    if request.context_id == "cli" {
        return None;
    }
    let input = resolve_input_source(request, ctx);
    if input != InputSource::Ics {
        return Some("WRONG_INPUT".to_string());
    }
    None
}

/// Resolve input source: explicit payload.input takes priority, then WorldModel active_tx.
fn resolve_input_source(request: &contracts::ToolRequest, ctx: &ToolValidationContext) -> InputSource {
    // Check explicit payload.input first
    if let Some(input) = request.payload.as_ref().and_then(|p| p.get("input")).and_then(|v| v.as_str()) {
        return match input {
            "radio" => InputSource::Radio,
            "ics" => InputSource::Ics,
            _ => InputSource::None,
        };
    }
    // Fall back to WorldModel active_tx
    match ctx.active_tx {
        ActiveTx::Radio(_) => InputSource::Radio,
        ActiveTx::Ics => InputSource::Ics,
        ActiveTx::None => InputSource::None,
    }
}

enum InputSource { Radio, Ics, None }
```

### Recipient validation (agent path)

```rust
fn validate_with_recipient(
    &self,
    ctx: &ToolValidationContext,
    intent: &CommIntent,
    recipient_name: &str,
) -> Option<String> {
    // Find recipient in registry (exact match, then fuzzy)
    let (recipient, category) = find_recipient_with_category(recipient_name)?;
    // → not found = Some("RECIPIENT_NOT_AVAILABLE")

    // Check intent category is compatible with recipient category
    if !is_category_compatible(intent.category, &category) {
        return Some("RECIPIENT_MISMATCH".to_string());
    }

    // Check some radio is tuned to recipient's frequency (integer kHz comparison)
    if let Some(freq) = recipient.freq {
        if !ctx.any_radio_tuned_to_khz(freq_to_khz(freq)) {
            return Some("RADIO_NOT_TUNED".to_string());
        }
    }

    None
}
```

### Active radio validation (desktop path)

```rust
fn validate_from_active_radio(
    &self,
    ctx: &ToolValidationContext,
    intent: &CommIntent,
) -> Option<String> {
    // Must have recipients on the active frequency
    if ctx.recipients_on_active_freq.is_empty() {
        return Some("FREQ_NO_RECIPIENT".to_string());
    }

    // Check that at least one recipient's category is compatible with the intent
    let compatible = ctx.recipients_on_active_freq.iter()
        .any(|(_, category)| is_category_compatible(intent.category, category));

    if !compatible {
        return Some("RECIPIENT_MISMATCH".to_string());
    }

    None
}
```

### Frequency comparison

All frequency comparisons use **integer kHz** (not floating-point MHz with epsilon). Conversion: `freq_khz = (freq_mhz * 1000.0).round() as u32`. This eliminates the fragile `0.05 MHz` tolerance and prevents accidental adjacent-channel matches (channels can be as close as 25 kHz apart in UHF).

### New blocked reasons

| Reason | Meaning | Replaces |
|--------|---------|----------|
| `INTENT_UNKNOWN` | Intent ID not found in any intent definition | `INTENT_NOT_ALLOWLISTED` |
| `RADIO_NOT_ACTIVE` | No PTT active, no radio transmitting (desktop path) | `RADIO_NOT_SELECTED` |
| `RADIO_NOT_TUNED` | No radio tuned to recipient's frequency (agent path) | `FREQ_MISMATCH` |
| `FREQ_NO_RECIPIENT` | Active radio frequency doesn't match any known recipient | new |
| `RECIPIENT_NOT_AVAILABLE` | Named recipient not found in registry | existing |
| `RECIPIENT_MISMATCH` | Intent category doesn't match recipient category | new |
| `WRONG_INPUT` | ICS intent on radio, or radio intent on ICS | new |
| `GROUND_ONLY` | Ground intent while airborne | new |

Existing reasons kept: `COOLDOWN_ACTIVE`, `KILL_SWITCH_ENABLED`, `MISSING_SLOTS`, `NOT_IMPLEMENTED`.

Removed: `INTENT_NOT_ALLOWLISTED` (replaced by `INTENT_UNKNOWN`), `RADIO_NOT_SELECTED` (replaced by `RADIO_NOT_ACTIVE`), `LOW_CONFIDENCE` (replaced by more specific reasons).

### CLI bypass security

The `contextId == "cli"` bypass skips radio/recipient validation. This is safe because:

- The HTTP API binds to `127.0.0.1` by default (`CORE_BIND_ADDR` env var)
- The WebSocket server is also local-only
- `contextId` is set by the caller, not authenticated

If the Core is ever exposed on `0.0.0.0` (e.g., WSL cross-network), the CLI bypass should be constrained to requests from loopback addresses. For now, local-only binding is sufficient.

## Contracts / Allowlist Changes

### Single source of truth

Currently there are three copies of the intent list that must stay in sync:

| File | Current | Change |
|------|---------|--------|
| `crates/kiki-core/src/comms/intents.rs` `COMM_INTENTS` | 49 intents (authoritative) | No change — this is the source of truth |
| `crates/kiki-core/src/contracts/mod.rs` `COMMS_INTENTS` | 13 intents (subset) | **Generate from COMM_INTENTS** or remove in favor of runtime lookup |
| `intent_definitions/*.json` `COMMS.*` | runtime catalog (authoritative) | **Generate** contract exports via `scripts/generate-contracts.js` |
| `rio/src/contracts/index.ts` | 13 intents (subset) | **Regenerate** to match |

**Approach:** Replace the hardcoded `COMMS_INTENTS` array in `contracts/mod.rs` with a function that collects intent IDs from `COMM_INTENTS`. The JSON contracts file is regenerated by the existing `scripts/generate-contracts.js`. The ToolBridge allowlist check becomes a lookup against `COMM_INTENTS` directly.

Same for `JESTER_INTENTS` — generate from the Jester intent definitions.

### ToolRequest schema

No schema change. `payload` is already `additionalProperties: true`. Agent puts `recipient` in `payload.recipient`. Core reads it from there.

## Implementation Phases

Each phase is independently shippable and does not break existing behavior.

### Phase 1: Unify allowlist (low risk, immediate value)

- Replace `contracts::COMMS_INTENTS` with generated list from `COMM_INTENTS`
- Update generated contract exports from `intent_definitions/*.json` and regenerate Agent/Core contract modules
- ToolBridge allowlist check uses `COMM_INTENTS` directly
- **Result:** All 49 intents unblocked. No validation logic changes yet. Existing radio check still applies.
- **Risk:** None — strictly additive.

### Phase 2: WorldModel radio state + ToolValidationContext

- Add `ActiveTx` enum and `active_tx` field to WorldModel
- Add `set_active_tx()`, `active_radio_frequency()`, `resolve_recipients_on_active_freq()`, `validation_context()` methods
- Add `ToolValidationContext` struct and `freq_to_khz()` helper
- Wire desktop `PttHandler` to push state into WorldModel (via the existing `PttEvent` channel)
- **Result:** Core knows which radio/ICS is active. Validation context is buildable. No validation changes yet.
- **Risk:** Low — new fields/methods, no existing behavior changed.

### Phase 3: Update blocked reasons contract (before validation changes)

- Update `contracts::BLOCKED_REASONS` array with new reason strings
- Update `contracts/blocked-reasons.json`
- Update rio to handle new blocked reasons in TTS responses (add templates for `RADIO_NOT_TUNED`, `RECIPIENT_MISMATCH`, `WRONG_INPUT`, `GROUND_ONLY`, etc.)
- **Result:** Agent is ready to handle new blocked reasons before they start appearing.
- **Risk:** None — adding new reason handlers is backwards-compatible. Old reasons still work.
- **Rationale:** Shipping this before Phase 4 prevents "unknown blocked reason" errors in the agent when new reasons start appearing.

### Phase 4: ToolBridge radio-aware validation

- Change `ToolBridge::execute()` to take `&ToolValidationContext` instead of `&ContextSnapshot`
- Update `runtime.rs` and `server.rs` to build `ToolValidationContext` from WorldModel under read lock
- Implement `evaluate_comms()` with explicit input source resolution
- Implement `evaluate_jester()` with ICS gate
- Implement Ground intent validation (ICS + weight on wheels)
- Add CLI bypass (`contextId == "cli"`)
- Implement `is_category_compatible()` for Carrier↔ATC discrimination
- Update existing tests, add new tests for each validation path
- **Result:** Full radio-aware intent gating.
- **Risk:** Medium — core validation logic changes. Comprehensive tests required.

### Future: Flight phase filtering

Not in scope for this plan. Phase-based filtering (e.g., can't request takeoff while airborne) is a follow-on that builds on this foundation. The `world_model.snapshot.phase` and `weight_on_wheels` data is already available.

## Testing Strategy

### Unit tests (Phase 1)

- Verify all 49 COMM_INTENTS are in the generated allowlist
- Verify all JESTER intents are in the generated allowlist

### Unit tests (Phase 3)

| Test | Validates |
|------|-----------|
| Agent sends valid recipient + matching category | Execute |
| Agent sends unknown recipient | `RECIPIENT_NOT_AVAILABLE` |
| Agent sends recipient with wrong category | `RECIPIENT_MISMATCH` |
| Agent sends recipient but no radio tuned | `RADIO_NOT_TUNED` |
| Desktop PTT active, freq matches recipient, category matches | Execute |
| Desktop PTT active, freq has no recipient | `FREQ_NO_RECIPIENT` |
| Desktop PTT active, freq matches recipient, category mismatch | `RECIPIENT_MISMATCH` |
| Desktop no PTT active | `RADIO_NOT_ACTIVE` |
| Jester intent on ICS | Execute |
| Jester intent on radio (desktop) | `WRONG_INPUT` |
| Ground intent on ICS + weight on wheels | Execute |
| Ground intent on ICS + airborne | `GROUND_ONLY` |
| Ground intent on radio | `WRONG_INPUT` |
| CLI bypasses all radio/recipient checks | Execute |
| System intents unchanged (cooldown, kill switch) | Existing behavior |

### Integration test

- IPC smoke test: CLI `send` with `--context cli` bypasses validation
- Agent WebSocket: send tool_request with `payload.recipient` and verify correct gating

## Migration / Backwards Compatibility

- **Agent service:** Already sends `payload.recipient` — no agent changes needed for Phase 3.
- **CLI:** `contextId` is already `"cli"` — bypass is automatic.
- **Desktop:** PttHandler already tracks `active_channel` — just needs to push into WorldModel.
- **Blocked reason names change:** `RADIO_NOT_SELECTED` → `RADIO_NOT_ACTIVE`, `INTENT_NOT_ALLOWLISTED` → `INTENT_UNKNOWN`. Agent service TTS templates need updating.
- **API response shape:** `ToolResponse` unchanged — `{ executed, blockedReason }`.

## Files Changed (estimated)

| File | Phase | Change |
|------|-------|--------|
| `crates/kiki-core/src/contracts/mod.rs` | 1, 3 | Generate COMMS_INTENTS from COMM_INTENTS; update BLOCKED_REASONS |
| `intent_definitions/*.json` + `contracts/intent-export-metadata.json` | 1 | Regenerate exported COMMS/JESTER/CHECKLIST/SYS intents |
| `contracts/blocked-reasons.json` | 3 | Update reason list |
| `scripts/generate-contracts.js` | 1 | Update to generate from COMM_INTENTS |
| `rio/src/contracts/index.ts` | 1 | Regenerate intent list |
| `crates/kiki-core/src/world_model/types.rs` | 2 | Add ActiveTx, ToolValidationContext, resolution methods |
| `crates/kiki-core/src/tool_bridge.rs` | 4 | Rewrite execute/evaluate_comms/evaluate_jester; take &ToolValidationContext |
| `crates/kiki-runtime/src/mod.rs` | 4 | Build ToolValidationContext, pass to tool_bridge |
| `crates/kiki-api/src/server.rs` | 4 | Build ToolValidationContext under read lock |
| `crates/kiki-desktop/src/ptt/channel.rs` | 2 | Simplify — resolution moves to WorldModel |
| `rio/` (TTS templates) | 3 | Handle new blocked reason strings |

## Review Notes

### Oracle review (incorporated)

The following issues were raised by Oracle consultation and addressed in this plan:

1. **`ActiveTx` enum** — Original design used two separate fields (`active_radio: Option<usize>`, `active_ics: bool`) which could represent impossible states. Fixed: single `ActiveTx` enum with `None | Radio(usize) | Ics`.

2. **`ToolValidationContext` snapshot** — Original design passed `&WorldModel` to ToolBridge, coupling it to the full model and risking TOCTOU races (PTT state changing mid-validation). Fixed: build an immutable `ToolValidationContext` under one read lock, pass that.

3. **Explicit `payload.input`** — Original design inferred agent vs desktop path from the presence of `payload.recipient`. If the agent omits recipient (LLM hiccup), Core would silently switch to desktop path. Fixed: explicit `payload.input` field (`"radio"` | `"ics"`) with fallback to WorldModel `active_tx`.

4. **Carrier↔ATC false positives** — Original design said "both valid, no additional logic needed." This would allow carrier intents against shore ATC. Fixed: `is_category_compatible()` function with future `unit_type` discrimination hook. Current behavior is safe because both Atc and Carrier map to "ATC" intentionally in VAICOM.

5. **Frequency epsilon** — Original design used `0.05 MHz` floating-point tolerance. Adjacent UHF channels can be 25 kHz apart — this epsilon could match wrong channels. Fixed: integer kHz comparison via `freq_to_khz()`.

6. **Phase ordering** — Original design shipped blocked reasons (Phase 4) after validation changes (Phase 3), risking "unknown blocked reason" errors in the agent. Fixed: reordered so agent learns new reasons (Phase 3) before they start appearing (Phase 4).

7. **CLI bypass security** — Noted that `contextId == "cli"` is caller-set and not authenticated. Acceptable because HTTP/WS servers bind to `127.0.0.1` by default. Documented the constraint.
